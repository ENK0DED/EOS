//! When the service is announced, changed and withdrawn (`MdnsAnnouncement`).

use std::future::Future;
use std::io;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::SERVICE_TYPE;
use crate::host::{System, detect, hostname, instance_name, is_loopback_host, load_instance_id};
use crate::network::{Interfaces, Network, Sockets, Versions};
use crate::record::Service;

/// `API_BASE_PATH`, announced as `path`.
const API_BASE_PATH: &str = "/v1";

/// `STOP_TIMEOUT_SEC`: the longest time for the withdrawal.
const STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// `REFRESH_INTERVAL_SEC`: how often the addresses are checked.
const REFRESH_INTERVAL: Duration = Duration::from_secs(300);

/// `RETRY_INTERVAL_SEC`: the same while there is no address or after a failure.
const RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// The level of a [`Message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// `logger.debug`: a problem that was logged before.
    Debug,
    /// `logger.info`.
    Info,
    /// `logger.warning`.
    Warning,
}

/// A log message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// Its level.
    pub severity: Severity,
    /// The message of the reference. It can name addresses, the host and folders.
    pub text: String,
    /// The same without them.
    pub summary: &'static str,
}

/// Takes the messages.
pub type Log = Arc<dyn Fn(&Message) + Send + Sync>;

/// The settings the announcement needs.
#[derive(Clone, Debug)]
pub struct Settings {
    /// `server.mdns_enabled`.
    pub enabled: bool,
    /// `server.host`: the address the server listens on.
    pub host: String,
    /// `server.mdns_host`: the address to announce instead. One that can not be announced
    /// is a problem that is told, no reason to announce others.
    pub mdns_host: Option<String>,
    /// `server.port`.
    pub port: u16,
    /// `server.eosdash_port`, if `server.startup_eosdash` is set.
    pub eosdash_port: Option<u16>,
    /// The version of the server.
    pub version: String,
    /// The data folder, which keeps the instance identifier.
    pub data_folder: PathBuf,
}

/// `build_service_info`. The host name of the service is its own, as the operating system can
/// announce that of the machine with other addresses.
#[must_use]
pub fn service(
    settings: &Settings,
    instance_id: &str,
    addresses: Vec<IpAddr>,
    hostname: &str,
) -> Service {
    let mut properties = vec![
        ("version".to_owned(), settings.version.clone()),
        ("path".to_owned(), API_BASE_PATH.to_owned()),
        ("id".to_owned(), instance_id.to_owned()),
    ];
    if let Some(port) = settings.eosdash_port {
        properties.push(("eosdash_port".to_owned(), port.to_string()));
    }
    let prefix = instance_id.split('-').next().unwrap_or_default();
    Service {
        kind: SERVICE_TYPE.to_owned(),
        instance: instance_name(hostname, instance_id),
        server: format!("eos-{prefix}.local."),
        port: settings.port,
        properties,
        addresses,
    }
}

fn joined(addresses: &[IpAddr]) -> String {
    let texts: Vec<String> = addresses.iter().map(ToString::to_string).collect();
    texts.join(", ")
}

/// Same addresses in any order.
fn same_set(a: &[IpAddr], b: &[IpAddr]) -> bool {
    a.iter().all(|address| b.contains(address)) && b.iter().all(|address| a.contains(address))
}

/// The addresses of a service. One with a zone (`2001:db8::1%eth0`) can not be announced;
/// the error is that of `socket.inet_pton`, which zeroconf calls.
fn parsed(addresses: &[String]) -> io::Result<Vec<IpAddr>> {
    let parsed = addresses.iter().map(|address| address.parse());
    let parsed: Result<_, _> = parsed.collect();
    parsed.map_err(|_| io::Error::other("illegal IP address string passed to inet_pton"))
}

/// The announcement of the server while it runs.
pub struct Announcement<N = Sockets> {
    settings: Settings,
    log: Log,
    network: Option<N>,
    /// The service while it is announced.
    service: Option<Service>,
    interfaces: Interfaces,
    /// The identifier and the host name, read before the first announcement.
    names: Option<(String, String)>,
    problem: Option<String>,
}

impl<N: Network> Announcement<N> {
    /// The announcement, `None` if it is disabled or no other host could connect.
    #[must_use]
    pub fn new(settings: Settings, log: Log) -> Option<Self> {
        let reason = if !settings.enabled {
            Some((
                "mDNS announcement is disabled (server.mdns_enabled).".to_owned(),
                "mDNS announcement is disabled (server.mdns_enabled).",
            ))
        } else if settings.mdns_host.is_none() && is_loopback_host(&settings.host) {
            Some((
                format!(
                    "No mDNS announcement: EOS listens on the loopback address '{}' only, which \
                     other hosts can not reach. Set server.mdns_host to announce an address.",
                    settings.host
                ),
                "No mDNS announcement: EOS listens on a loopback address only, which other \
                 hosts can not reach. Set server.mdns_host to announce an address.",
            ))
        } else {
            None
        };
        if let Some((text, summary)) = reason {
            log(&Message {
                severity: Severity::Info,
                text,
                summary,
            });
            return None;
        }
        Some(Self {
            settings,
            log,
            network: None,
            service: None,
            interfaces: Interfaces::All,
            names: None,
            problem: None,
        })
    }

    /// Announce the server until `stop` ends, then withdraw it, which takes a second at most.
    pub async fn run(mut self, stop: impl Future<Output = ()>) {
        tokio::select! {
            () = self.refreshes() => {}
            () = stop => {}
        }
        self.stop().await;
    }

    async fn refreshes(&mut self) {
        loop {
            let host = self.settings.host.clone();
            let mdns_host = self.settings.mdns_host.clone();
            let mut search =
                tokio::task::spawn_blocking(move || detect(&System, &host, mdns_host.as_deref()));
            // Other hosts still get answers while a name server is slow.
            let found = loop {
                tokio::select! {
                    found = &mut search => break found,
                    () = self.serve(RETRY_INTERVAL) => {}
                }
            };
            let wait = match found {
                Ok((addresses, interfaces)) => self.refresh(addresses, interfaces).await,
                Err(error) => {
                    self.report_failure(&error.to_string());
                    RETRY_INTERVAL
                }
            };
            self.serve(wait).await;
        }
    }

    async fn serve(&mut self, time: Duration) {
        match &mut self.network {
            Some(network) => network.serve(time).await,
            None => tokio::time::sleep(time).await,
        }
    }

    fn info(&self, text: String, summary: &'static str) {
        (self.log)(&Message {
            severity: Severity::Info,
            text,
            summary,
        });
    }

    fn warn(&self, text: String, summary: &'static str) {
        (self.log)(&Message {
            severity: Severity::Warning,
            text,
            summary,
        });
    }

    /// `_report`: a problem is a warning once, its repeats are for debugging only.
    fn report(&mut self, text: String, summary: &'static str) {
        let severity = if self.problem.as_ref() == Some(&text) {
            Severity::Debug
        } else {
            Severity::Warning
        };
        (self.log)(&Message {
            severity,
            text: text.clone(),
            summary,
        });
        self.problem = Some(text);
    }

    fn report_failure(&mut self, error: &str) {
        self.report(
            format!(
                "EOS could not be announced via mDNS, EOS runs without it and tries again every \
                 30 s: {error}"
            ),
            "EOS could not be announced via mDNS, EOS runs without it and tries again every 30 s.",
        );
    }

    /// `_refresh`: announce the service or its changed addresses; the time to the next check.
    pub async fn refresh(&mut self, addresses: Vec<String>, interfaces: Interfaces) -> Duration {
        if addresses.is_empty() {
            let text = if self.service.is_none() {
                "EOS has no network address to announce yet via mDNS, it tries again every 30 s."
            } else {
                "EOS has no network address anymore, it keeps the last mDNS announcement and \
                 checks again every 30 s."
            };
            self.report(text.to_owned(), text);
            return RETRY_INTERVAL;
        }
        let done = match (&self.service, parsed(&addresses)) {
            (None, _) => self.register(&addresses, interfaces).await,
            (Some(service), Ok(addresses)) if !same_set(&addresses, &service.addresses) => {
                self.update(addresses, interfaces).await
            }
            (Some(_), parsed) => parsed.map(drop),
        };
        match done {
            Ok(()) => self.problem = None,
            Err(error) => self.report_failure(&error.to_string()),
        }
        if self.service.is_some() && self.problem.is_none() {
            REFRESH_INTERVAL
        } else {
            RETRY_INTERVAL
        }
    }

    /// The identifier and the host name. A test gives its own.
    pub fn set_names(&mut self, instance_id: &str, hostname: &str) {
        self.names = Some((instance_id.to_owned(), hostname.to_owned()));
    }

    async fn names(&mut self) -> io::Result<(String, String)> {
        let id = if let Some((id, name)) = &self.names {
            return Ok((id.clone(), name.clone()));
        } else {
            let folder = self.settings.data_folder.clone();
            let read = tokio::task::spawn_blocking(move || {
                let mut messages = Vec::new();
                let id = load_instance_id(&folder, &mut |text| messages.push(text.to_owned()));
                (id, messages)
            });
            let (id, messages) = read.await.map_err(io::Error::other)?;
            for text in messages {
                self.warn(text, "The mDNS instance id can not be read or stored.");
            }
            id?
        };
        let names = (id, hostname());
        self.names = Some(names.clone());
        Ok(names)
    }

    async fn register(&mut self, addresses: &[String], interfaces: Interfaces) -> io::Result<()> {
        let (id, hostname) = self.names().await?;
        let addresses = parsed(addresses)?;
        let versions = Versions::of(&addresses);
        let mut service = service(&self.settings, &id, addresses, &hostname);
        // Kept here, so that a stop while it registers closes the sockets too.
        let network = self.network.insert(N::open(&interfaces, versions)?);
        self.interfaces = interfaces;
        if let Err(error) = network.register(&mut service).await {
            self.network = None;
            return Err(error);
        }
        self.info(
            format!(
                "EOS announced via mDNS as '{}' on {} port {}.",
                service.name(),
                joined(&service.addresses),
                service.port
            ),
            "EOS announced via mDNS.",
        );
        self.service = Some(service);
        Ok(())
    }

    async fn update(&mut self, addresses: Vec<IpAddr>, interfaces: Interfaces) -> io::Result<()> {
        let (Some(network), Some(service)) = (&mut self.network, &mut self.service) else {
            return Ok(());
        };
        if interfaces != self.interfaces {
            let versions = Versions::of(&addresses);
            network.set_interfaces(&interfaces, versions).await?;
            self.interfaces = interfaces;
        }
        let changed = Service {
            addresses,
            ..service.clone()
        };
        // After a failure the announced addresses stay, so that the next check tries again.
        network.update(&changed).await?;
        let text = joined(&changed.addresses);
        *service = changed;
        self.info(
            format!("mDNS announcement of EOS updated to {text}."),
            "mDNS announcement of EOS updated.",
        );
        Ok(())
    }

    /// `stop`: withdraw the service and close the sockets.
    pub async fn stop(&mut self) {
        let service = self.service.take();
        // Dropping the sockets closes them.
        let network = self.network.take();
        let (Some(service), Some(mut network)) = (service, network) else {
            return;
        };
        let withdrawal = tokio::time::timeout(STOP_TIMEOUT, network.unregister(&service));
        let problem = match withdrawal.await {
            Ok(Ok(())) => {
                let text = "mDNS announcement of EOS withdrawn.";
                return self.info(text.to_owned(), text);
            }
            Ok(Err(error)) => error.to_string(),
            Err(late) => late.to_string(),
        };
        self.warn(
            format!("mDNS announcement of EOS could not be withdrawn cleanly: {problem}"),
            "mDNS announcement of EOS could not be withdrawn cleanly.",
        );
    }
}
