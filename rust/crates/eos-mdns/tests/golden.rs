//! Replay of the cases of `parity/targets/mdns.py` that need no bytes, and the instance
//! identifier. Nothing is sent: a stand-in takes the place of the sockets.

use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eos_mdns::host::{Host, detect, instance_name, is_loopback_host, load_instance_id};
use eos_mdns::{Announcement, Interfaces, Network, Service, Settings, Severity, Versions};
use eos_parity::{Case, Map, Report, Value};

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn addresses(value: &Value) -> Vec<IpAddr> {
    let list = value.as_list().unwrap();
    list.iter()
        .map(|item| text(item).parse().unwrap())
        .collect()
}

fn shown(addresses: &[IpAddr]) -> Value {
    Value::list(
        addresses
            .iter()
            .map(|address| Value::from(address.to_string())),
    )
}

fn choice(interfaces: &Interfaces) -> Value {
    match interfaces {
        Interfaces::All => "all".into(),
        Interfaces::Of(addresses) => shown(addresses),
    }
}

#[test]
fn names() {
    let case = Case::load("mdns/instance_name").unwrap();
    let mut report = Report::new();
    for call in &case.calls {
        let name = instance_name(
            text(&call.args()["hostname"]),
            text(&call.args()["instance_id"]),
        );
        report.add(call.compare_result(name));
    }
    report.finish();
    let case = Case::load("mdns/is_loopback_host").unwrap();
    let mut report = Report::new();
    for call in &case.calls {
        report.add(call.compare_result(is_loopback_host(text(&call.args()["host"]))));
    }
    report.finish();
}

struct Described<'a>(&'a Map);

impl Host for Described<'_> {
    fn interfaces(&self) -> Vec<(String, IpAddr)> {
        let rows = self.0["interfaces"].as_list().unwrap().iter();
        let rows = rows.map(|row| row.as_list().unwrap());
        rows.map(|row| {
            let address = text(&row[1]).split('%').next().unwrap();
            (text(&row[0]).to_owned(), address.parse().unwrap())
        })
        .collect()
    }

    fn default_route(&self, v6: bool) -> Option<IpAddr> {
        let routes = self.0["routes"].as_map().unwrap();
        let route = routes.get(if v6 { "6" } else { "4" })?;
        Some(text(route).parse().unwrap())
    }

    fn resolve(&self, name: &str) -> Vec<IpAddr> {
        let found = self.0["names"].as_map().unwrap().get(name);
        let found = found
            .map_or(&[][..], |found| found.as_list().unwrap())
            .iter();
        found
            .map(|item| text(item).split('%').next().unwrap().parse().unwrap())
            .collect()
    }
}

#[test]
fn addresses_to_announce() {
    let case = Case::load("mdns/detect").unwrap();
    let mut report = Report::new();
    for call in &case.calls {
        let host = Described(call.args()["host"].as_map().unwrap());
        let mdns_host = call.args()["mdns_host"].as_str().ok();
        let (found, interfaces) = detect(&host, text(&call.args()["bind"]), mdns_host);
        let without_zone = |address: &String| address.split('%').next().unwrap().parse().unwrap();
        let plain: Vec<IpAddr> = found.iter().map(without_zone).collect();
        let versions = match plain.as_slice() {
            [] => Value::Null,
            plain => format!("{:?}", Versions::of(plain)).into(),
        };
        let found = Value::list(found.iter().map(String::as_str));
        let choice = match interfaces {
            Interfaces::All => "all".into(),
            Interfaces::Of(addresses) => {
                assert_eq!(addresses, plain);
                found.clone()
            }
        };
        let result = Value::List(vec![found, choice, versions]);
        report.add(call.compare_result(result));
    }
    report.finish();
}

/// The calls, and the failures a step wants.
#[derive(Default)]
struct Script {
    calls: Vec<Value>,
    fails: Vec<(String, String)>,
}

static SCRIPT: Mutex<Option<Script>> = Mutex::new(None);

fn act(name: &str, details: Vec<Value>) -> io::Result<()> {
    let mut script = SCRIPT.lock().unwrap();
    let script = script.get_or_insert_default();
    let mut call = vec![Value::from(name)];
    call.extend(details);
    script.calls.push(Value::List(call));
    match script.fails.iter().find(|(call, _)| call == name) {
        Some((_, error)) => Err(io::Error::other(error.clone())),
        None => Ok(()),
    }
}

struct StandIn;

impl Drop for StandIn {
    fn drop(&mut self) {
        act("close", vec![]).unwrap();
    }
}

impl Network for StandIn {
    fn open(interfaces: &Interfaces, versions: Versions) -> io::Result<Self> {
        let details = vec![choice(interfaces), format!("{versions:?}").into()];
        act("open", details).map(|()| Self)
    }

    async fn register(&mut self, service: &mut Service) -> io::Result<()> {
        let details = vec![
            service.name().into(),
            shown(&service.addresses),
            true.into(),
        ];
        act("register", details)
    }

    async fn set_interfaces(&mut self, interfaces: &Interfaces, v: Versions) -> io::Result<()> {
        act(
            "interfaces",
            vec![choice(interfaces), format!("{v:?}").into()],
        )
    }

    async fn update(&mut self, service: &Service) -> io::Result<()> {
        act("update", vec![shown(&service.addresses)])
    }

    async fn unregister(&mut self, _: &Service) -> io::Result<()> {
        act("unregister", vec![])
    }

    async fn serve(&mut self, _: Duration) {}
}

fn settings(host: &str) -> Settings {
    Settings {
        enabled: true,
        host: host.to_owned(),
        mdns_host: None,
        port: 8503,
        eosdash_port: Some(8504),
        version: "1".to_owned(),
        data_folder: "unused".into(),
    }
}

#[test]
fn refreshes_and_stop() {
    let case = Case::load("mdns/run").unwrap();
    let mut report = Report::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    for call in &case.calls {
        let logged = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&logged);
        let host = text(&call.args()["settings"].as_map().unwrap()["host"]);
        let mut announcement = Announcement::<StandIn>::new(
            settings(host),
            Arc::new(move |message: &eos_mdns::Message| {
                let level = match message.severity {
                    Severity::Debug => "DEBUG",
                    Severity::Info => "INFO",
                    Severity::Warning => "WARNING",
                };
                let entry = [Value::from(level), message.text.as_str().into()];
                log.lock().unwrap().push(Value::list(entry));
            }),
        )
        .unwrap();
        announcement.set_names("3f0a9d52-7c1e-4b57-9a43-0c5f8e21d6b4", "home.lan");
        let mut found = Vec::new();
        let mut keep = |waits: Value| {
            let script = SCRIPT.lock().unwrap().take().unwrap_or_default();
            let logged = std::mem::take(&mut *logged.lock().unwrap());
            found.push(Value::map([
                ("calls", Value::List(script.calls)),
                ("logged", Value::List(logged)),
                ("waits", waits),
            ]));
        };
        for step in call.args()["steps"].as_list().unwrap() {
            let step = step.as_map().unwrap();
            let fails = step.get("fails").map(|fails| fails.as_map().unwrap());
            let fails = fails.into_iter().flat_map(|fails| fails.iter());
            *SCRIPT.lock().unwrap() = Some(Script {
                calls: vec![],
                fails: fails
                    .map(|(name, error)| (name.to_string(), text(error).to_owned()))
                    .collect(),
            });
            let found = step["addresses"].as_list().unwrap().iter();
            let found: Vec<String> = found.map(|address| text(address).to_owned()).collect();
            let interfaces = match step.get("interfaces") {
                Some(_) => Interfaces::All,
                None => Interfaces::Of(addresses(&step["addresses"])),
            };
            let waits = runtime.block_on(announcement.refresh(found, interfaces));
            keep(waits.as_secs_f64().into());
        }
        runtime.block_on(announcement.stop());
        keep(Value::Null);
        report.add(call.compare_result(Value::List(found)));
    }
    report.finish();
}

#[test]
fn no_announcement_if_disabled_or_on_loopback() {
    let logged = Arc::new(Mutex::new(Vec::new()));
    let start = |settings: Settings| {
        let log = Arc::clone(&logged);
        let keep = move |message: &eos_mdns::Message| {
            assert_eq!(message.severity, Severity::Info);
            log.lock().unwrap().push(message.text.clone());
        };
        Announcement::<StandIn>::new(settings, Arc::new(keep)).is_some()
    };
    let disabled = Settings {
        enabled: false,
        ..settings("0.0.0.0")
    };
    assert!(!start(disabled));
    assert!(!start(settings("127.0.0.1")));
    let configured = Settings {
        mdns_host: Some("192.0.2.1".to_owned()),
        ..settings("127.0.0.1")
    };
    assert!(start(configured));
    assert!(start(settings("0.0.0.0")));
    assert_eq!(
        *logged.lock().unwrap(),
        [
            "mDNS announcement is disabled (server.mdns_enabled).",
            "No mDNS announcement: EOS listens on the loopback address '127.0.0.1' only, which \
             other hosts can not reach. Set server.mdns_host to announce an address."
        ]
    );
}

#[test]
fn the_identifier_of_the_installation_is_kept() {
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("instance_id");
    drop(std::fs::remove_dir_all(&root));
    let folder = root.join("data");
    let file = folder.join("instance_id");
    let messages = Mutex::new(Vec::new());
    let load = |folder: &std::path::Path| {
        let mut warn = |text: &str| messages.lock().unwrap().push(text.to_owned());
        load_instance_id(folder, &mut warn).unwrap()
    };
    let first = load(&folder);
    assert_eq!((first.len(), &first[14..15]), (36, "4"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), first);
    assert_eq!(load(&folder), first);
    // Forms `uuid.UUID` takes.
    std::fs::write(&file, " {3F0A9D52-7c1e4b579a430c5f8e21d6b4}\n").unwrap();
    assert_eq!(load(&folder), "3f0a9d52-7c1e-4b57-9a43-0c5f8e21d6b4");
    assert!(messages.lock().unwrap().is_empty());
    std::fs::write(&file, "not a uuid").unwrap();
    let second = load(&folder);
    assert_ne!(second, first);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), second);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    assert!(messages.lock().unwrap()[0].contains("is not usable, creating a new one"));
    // A folder that can not be written gives an identifier for this run.
    let other = root.join("file");
    std::fs::write(&other, "").unwrap();
    assert_eq!(load(&other).len(), 36);
    let last = messages.lock().unwrap().pop().unwrap();
    assert!(last.contains("it changes with the next start"), "{last}");
    std::fs::remove_dir_all(&root).unwrap();
}
