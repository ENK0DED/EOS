//! The announcement of the server on the local network while it runs (`MdnsAnnouncement` of
//! `akkudoktoreos/server/eos.py`). It has its own task and never stops the server.
use crate::{
    installation::{integer, text},
    startup::EOS_VERSION,
};
use eos_config::config::ConfigEos;
use eos_http::log::Level;
use eos_logging::Logger;
use eos_mdns::{Announcement, Network, Settings, Severity};
use eos_pydantic::value::Value;
use std::sync::Arc;
use tokio::{sync::oneshot, task::JoinHandle};

fn flag(config: &ConfigEos, key: &str) -> bool {
    matches!(config.get_nested_value(key), Ok(Value::Bool(true)))
}

fn port(config: &ConfigEos, key: &str) -> Option<u16> {
    integer(config, key).and_then(|port| u16::try_from(port).ok())
}

/// The settings at the start. Changes take effect after a restart, as those of the listener.
pub(crate) fn settings(config: &ConfigEos) -> Settings {
    let eosdash = flag(config, "server/startup_eosdash");
    Settings {
        enabled: flag(config, "server/mdns_enabled"),
        host: text(config, "server/host").unwrap_or_default(),
        mdns_host: text(config, "server/mdns_host").and_then(|host| host.parse().ok()),
        port: port(config, "server/port").unwrap_or_default(),
        eosdash_port: port(config, "server/eosdash_port").filter(|_| eosdash),
        version: EOS_VERSION.to_owned(),
        data_folder: text(config, "general/data_folder_path")
            .unwrap_or_default()
            .into(),
    }
}

/// A running announcement.
pub(crate) struct Running {
    /// Dropped to stop it.
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// Start the announcement, unless it is disabled or no other host could connect. The log gets
/// the messages without addresses, the host name and folders.
pub(crate) fn start<N: Network + 'static>(settings: Settings, log: Arc<Logger>) -> Option<Running> {
    let log = move |message: &eos_mdns::Message| {
        let level = match message.severity {
            Severity::Debug => Level::Debug,
            Severity::Info => Level::Info,
            Severity::Warning => Level::Warning,
        };
        log.event(level, message.summary);
    };
    let announcement = Announcement::<N>::new(settings, Arc::new(log))?;
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(announcement.run(async {
        drop(stopped.await);
    }));
    Some(Running { stop, task })
}

impl Running {
    /// Withdraw the announcement, which takes a second at most.
    pub async fn stop(self) {
        drop(self.stop);
        drop(self.task.await);
    }
}
