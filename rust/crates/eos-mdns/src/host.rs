//! What the host tells: the addresses to announce, the names, and the instance identifier.

use std::fs;
use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use nix::ifaddrs::getifaddrs;

use crate::network::Interfaces;

/// `INSTANCE_ID_FILENAME`, in the data folder.
const INSTANCE_ID_FILENAME: &str = "instance_id";

/// `INSTANCE_ID_PREFIX_LENGTH`: characters of the identifier in the instance name.
const INSTANCE_ID_PREFIX_LENGTH: usize = 4;

/// `_MAX_INSTANCE_NAME_BYTES`: a DNS label without the `-99` of a name conflict.
const MAX_INSTANCE_NAME_BYTES: usize = 63 - "-99".len();

/// `VIRTUAL_INTERFACE_PREFIXES`: interfaces of containers, virtual machines and tunnels, whose
/// addresses clients on the local network do not use.
const VIRTUAL_INTERFACE_PREFIXES: [&str; 13] = [
    "docker",
    "br-",
    "veth",
    "virbr",
    "bridge",
    "vEthernet",
    "utun",
    "tailscale",
    "wg",
    "podman",
    "cni",
    "flannel",
    "zt",
];

/// The network of a host.
pub trait Host {
    /// The interfaces by name with their addresses, those of IPv4 first.
    fn interfaces(&self) -> Vec<(String, IpAddr)>;
    /// The local address of the default route, for IPv6 or IPv4.
    fn default_route(&self, v6: bool) -> Option<IpAddr>;
    /// The addresses of a name, empty for an unknown one.
    fn resolve(&self, name: &str) -> Vec<IpAddr>;
}

/// The host this process runs on.
#[derive(Clone, Copy, Debug)]
pub struct System;

impl Host for System {
    fn interfaces(&self) -> Vec<(String, IpAddr)> {
        let mut found: Vec<(String, IpAddr)> = getifaddrs()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let address = entry.address?;
                let v4 = address.as_sockaddr_in().map(|v4| IpAddr::V4(v4.ip()));
                let v6 = || address.as_sockaddr_in6().map(|v6| IpAddr::V6(v6.ip()));
                Some((entry.interface_name, v4.or_else(v6)?))
            })
            .collect();
        found.sort_by_key(|(_, address)| address.is_ipv6());
        found
    }

    /// Connecting a UDP socket sends nothing: it only selects the route.
    fn default_route(&self, v6: bool) -> Option<IpAddr> {
        let (from, to): (IpAddr, IpAddr) = if v6 {
            let to = Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888);
            (Ipv6Addr::UNSPECIFIED.into(), to.into())
        } else {
            (
                Ipv4Addr::UNSPECIFIED.into(),
                Ipv4Addr::new(8, 8, 8, 8).into(),
            )
        };
        let probe = UdpSocket::bind((from, 0)).ok()?;
        probe.connect((to, 80)).ok()?;
        let address = probe.local_addr().ok()?.ip();
        (v6 || !address.is_loopback()).then_some(address)
    }

    fn resolve(&self, name: &str) -> Vec<IpAddr> {
        let found = (name, 0).to_socket_addrs().into_iter().flatten();
        found.map(|address: SocketAddr| address.ip()).collect()
    }
}

/// `_parse_address`: an IP address, also with a zone (`fe80::1%eth0`).
fn parse_address(value: &str) -> Option<IpAddr> {
    value.split('%').next()?.parse().ok()
}

/// `_is_announceable`: other hosts can reach the address.
fn is_announceable(address: IpAddr) -> bool {
    let address = address.to_canonical();
    let link_local = match address {
        IpAddr::V4(address) => address.is_link_local(),
        IpAddr::V6(address) => address.is_unicast_link_local(),
    };
    !(address.is_loopback() || link_local || address.is_unspecified())
}

/// `_is_loopback_host`: no other host can connect to a server that listens on `host`.
#[must_use]
pub fn is_loopback_host(host: &str) -> bool {
    host.to_lowercase() == "localhost"
        || parse_address(host).is_some_and(|address| address.to_canonical().is_loopback())
}

fn add_new(addresses: &mut Vec<IpAddr>, address: IpAddr) {
    if is_announceable(address) && !addresses.contains(&address) {
        addresses.push(address);
    }
}

/// `_interface_addresses`: that of the default route first, as some clients use only one.
fn interface_addresses(host: &dyn Host, v6: bool) -> Vec<IpAddr> {
    let mut addresses = Vec::new();
    if let Some(address) = host.default_route(v6) {
        add_new(&mut addresses, address);
    }
    let interfaces = host.interfaces();
    let mut names: Vec<&str> = Vec::new();
    for (name, _) in &interfaces {
        let is_virtual = VIRTUAL_INTERFACE_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix));
        if !is_virtual && !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    for name in names {
        for (other, address) in &interfaces {
            if other == name && address.is_ipv6() == v6 {
                add_new(&mut addresses, *address);
            }
        }
    }
    addresses
}

/// `_detect`: the addresses to announce for a server that listens on `bind`, or the configured
/// `mdns_host`, and the interfaces to announce them on. It can wait for a name server.
///
/// The addresses are texts, as `mdns_host` can be one that can not be announced (with a
/// zone): it is still the only one, see [`crate::Announcement::refresh`].
#[must_use]
pub fn detect(host: &dyn Host, bind: &str, mdns_host: Option<&str>) -> (Vec<String>, Interfaces) {
    if let Some(configured) = mdns_host {
        let address = parse_address(configured);
        let interfaces = interfaces_of(host, address.as_slice());
        return (vec![configured.to_owned()], interfaces);
    }
    let addresses = match parse_address(bind) {
        Some(address) if address.to_canonical().is_unspecified() => {
            interface_addresses(host, address.is_ipv6())
        }
        Some(address) => {
            let mut addresses = Vec::new();
            add_new(&mut addresses, address);
            addresses
        }
        None => {
            let mut addresses = Vec::new();
            for address in host.resolve(bind) {
                add_new(&mut addresses, address);
            }
            addresses
        }
    };
    let interfaces = interfaces_of(host, &addresses);
    (
        addresses.iter().map(IpAddr::to_string).collect(),
        interfaces,
    )
}

/// `listen_interfaces`: only those of the addresses, unless one is e.g. that of a proxy.
fn interfaces_of(host: &dyn Host, addresses: &[IpAddr]) -> Interfaces {
    let local = host.interfaces();
    let is_local = |address: &IpAddr| local.iter().any(|(_, other)| other == address);
    if !addresses.is_empty() && addresses.iter().all(is_local) {
        Interfaces::Of(addresses.to_vec())
    } else {
        Interfaces::All
    }
}

/// The host name.
pub(crate) fn hostname() -> String {
    nix::unistd::gethostname().map_or_else(
        |_| String::new(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// `instance_name`: `EOS (<host name>) <beginning of the identifier>`. The host name is
/// shortened so that the name still fits with the number of a name conflict.
#[must_use]
pub fn instance_name(hostname: &str, instance_id: &str) -> String {
    let short = match hostname.split('.').next() {
        None | Some("") => "unknown",
        Some(name) => name,
    };
    let prefix: String = instance_id
        .chars()
        .take(INSTANCE_ID_PREFIX_LENGTH)
        .collect();
    let suffix = format!(") {prefix}");
    let limit = MAX_INSTANCE_NAME_BYTES - "EOS (".len() - suffix.len();
    format!(
        "EOS ({}{suffix}",
        &short[..short.floor_char_boundary(limit)]
    )
}

fn uuid(digits: &str) -> String {
    let part = |from: usize, to: usize| &digits[from..to];
    [
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32),
    ]
    .join("-")
}

/// `str(uuid.UUID(text))`, which takes a UUID with or without hyphens, braces and prefixes.
fn parse_uuid(text: &str) -> Option<String> {
    let digits = text.trim().replace("urn:", "").replace("uuid:", "");
    let digits = digits.trim_matches(['{', '}']).replace('-', "");
    let valid = digits.len() == 32 && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
    valid.then(|| uuid(&digits.to_lowercase()))
}

fn random_hex<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `uuid.uuid4()`.
fn new_uuid() -> io::Result<String> {
    let mut bytes = random_hex::<16>()?;
    bytes[6] = bytes[6] & 0x0F | 0x40;
    bytes[8] = bytes[8] & 0x3F | 0x80;
    Ok(uuid(&hex(&bytes)))
}

/// Write a file that is there either complete or not at all; only its owner can read it.
fn store(folder: &Path, content: &str) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let temporary = folder.join(format!("tmp{}", hex(&random_hex::<8>()?)));
    let mut options = fs::OpenOptions::new();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let written = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, folder.join(INSTANCE_ID_FILENAME)));
    if written.is_err() {
        // The first error is the one to report.
        drop(fs::remove_file(&temporary));
    }
    written
}

/// `load_instance_id`: the random identifier of this installation, kept in the data folder.
/// `warn` gets a message if it can not be read or stored; it is then valid for this run only.
///
/// # Errors
///
/// The system has no random numbers.
pub fn load_instance_id(folder: &Path, warn: &mut dyn FnMut(&str)) -> io::Result<String> {
    let path = folder.join(INSTANCE_ID_FILENAME);
    let problem = match fs::read_to_string(&path) {
        Ok(text) => match parse_uuid(&text) {
            Some(id) => return Ok(id),
            None => Some("badly formed hexadecimal UUID string".to_owned()),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => Some(error.to_string()),
    };
    let shown = path.display();
    if let Some(problem) = problem {
        warn(&format!(
            "Instance id in '{shown}' is not usable, creating a new one: {problem}"
        ));
    }
    let id = new_uuid()?;
    if let Err(error) = store(folder, &id) {
        warn(&format!(
            "Instance id can not be stored in '{shown}', it changes with the next start: {error}"
        ));
    }
    Ok(id)
}
