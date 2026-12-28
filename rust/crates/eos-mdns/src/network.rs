//! The sockets of the announcement and the timing of its packets (zeroconf's `_core.py`,
//! `_engine.py` and `_utils/net.py`).

use std::future::{Future, poll_fn};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::task::Poll;
use std::time::Duration;

use nix::errno::Errno;
use nix::ifaddrs::getifaddrs;
use nix::net::if_::if_nametoindex;
use socket2::{Domain, SockAddr, SockRef, Socket, Type};
use tokio::io::ReadBuf;
use tokio::net::UdpSocket;
use tokio::time::Instant;

use crate::packet::{CLASS_IN, MAX_PACKET, Outgoing, Question};
use crate::record::{PTR, Record, Service};
use crate::responder::{PORT, Responder, To};

const GROUP_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const GROUP_V6: Ipv6Addr = Ipv6Addr::new(0xFF02, 0, 0, 0, 0, 0, 0, 0xFB);

/// Packets of a search for a free name, an announcement and a withdrawal.
const REPEATS: u32 = 3;

/// Milliseconds before the first probe, so that hosts that start at once do not collide.
const FIRST_PROBE: (u64, u64) = (150, 250);

/// The time between two probes, announcements and withdrawals.
const PROBE_INTERVAL: Duration = Duration::from_millis(500);
const ANNOUNCE_INTERVAL: Duration = Duration::from_millis(225);
const WITHDRAW_INTERVAL: Duration = Duration::from_millis(125);

/// The pause after a socket error, so that one that stays does not keep the processor busy.
const ERROR_PAUSE: Duration = Duration::from_millis(100);

/// The interfaces to announce a service on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Interfaces {
    /// Every one.
    All,
    /// Those with these addresses.
    Of(Vec<IpAddr>),
}

/// The IP versions to announce with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Versions {
    /// IPv4 only.
    V4Only,
    /// IPv6 only.
    V6Only,
    /// Both.
    All,
}

impl Versions {
    /// `_ip_version`: those of the announced addresses.
    #[must_use]
    pub fn of(addresses: &[IpAddr]) -> Self {
        let v6 = addresses.iter().filter(|address| address.is_ipv6()).count();
        match v6 {
            0 => Self::V4Only,
            count if count == addresses.len() => Self::V6Only,
            _ => Self::All,
        }
    }
}

/// `AsyncZeroconf`, as the announcement uses it. A test stands in for the network with it.
pub trait Network: Sized + Send {
    /// Open the sockets.
    ///
    /// # Errors
    ///
    /// There is no interface, or a socket can not be opened.
    fn open(interfaces: &Interfaces, versions: Versions) -> io::Result<Self>;

    /// Find a free name for the service and announce it. The service gets another name if
    /// another host has its own.
    fn register(&mut self, service: &mut Service) -> impl Future<Output = io::Result<()>> + Send;

    /// Use other interfaces.
    fn set_interfaces(
        &mut self,
        interfaces: &Interfaces,
        versions: Versions,
    ) -> impl Future<Output = io::Result<()>> + Send;

    /// Announce the changed records of the service.
    fn update(&mut self, service: &Service) -> impl Future<Output = io::Result<()>> + Send;

    /// Withdraw the service.
    fn unregister(&mut self, service: &Service) -> impl Future<Output = io::Result<()>> + Send;

    /// Answer other hosts for some time.
    fn serve(&mut self, time: Duration) -> impl Future<Output = ()> + Send;
}

fn random(from: u64, to: u64) -> u64 {
    let mut bytes = [0; 8];
    if getrandom::fill(&mut bytes).is_err() {
        return from;
    }
    from + u64::from_ne_bytes(bytes) % (to - from + 1)
}

/// An address of this host and the index of its interface, for IPv6.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Local {
    address: IpAddr,
    index: u32,
}

/// `normalize_interface_choice`.
fn local_addresses(interfaces: &Interfaces, versions: Versions) -> io::Result<Vec<Local>> {
    let mut all: Vec<Local> = Vec::new();
    for entry in getifaddrs()? {
        let Some(address) = entry.address else {
            continue;
        };
        let local = if let Some(v4) = address.as_sockaddr_in() {
            Local {
                address: v4.ip().into(),
                index: 0,
            }
        } else if let Some(v6) = address.as_sockaddr_in6() {
            Local {
                address: v6.ip().into(),
                index: if_nametoindex(entry.interface_name.as_str())?,
            }
        } else {
            continue;
        };
        if !all.contains(&local) {
            all.push(local);
        }
    }
    let Interfaces::Of(wanted) = interfaces else {
        all.retain(|local| match versions {
            Versions::All => true,
            Versions::V4Only => local.address.is_ipv4(),
            Versions::V6Only => local.address.is_ipv6(),
        });
        if all.is_empty() {
            return Err(io::Error::other(format!(
                "No interfaces to listen on, check that any interfaces have IP version \
                 IPVersion.{versions:?}"
            )));
        }
        return Ok(all);
    };
    let (v4, v6): (Vec<IpAddr>, Vec<IpAddr>) = wanted.iter().partition(|a| a.is_ipv4());
    let v4 = v4
        .into_iter()
        .map(|address| Ok(Local { address, index: 0 }));
    let v6 = v6.into_iter().map(|address| {
        let found = all.iter().find(|local| local.address == address).copied();
        found.ok_or_else(|| io::Error::other(format!("No adapter found for IP address {address}")))
    });
    v4.chain(v6).collect()
}

/// `new_socket`.
fn bind(address: SocketAddr, only_v6: Option<bool>) -> io::Result<Socket> {
    let socket = Socket::new(Domain::for_address(address), Type::DGRAM, None)?;
    if let Some(only_v6) = only_v6 {
        socket.set_only_v6(only_v6)?;
    }
    socket.set_reuse_address(true)?;
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    Ok(socket)
}

/// Errors of an interface that has no multicast or is just gone: the others still work.
fn is_expected(error: &io::Error) -> bool {
    let expected = [
        Errno::EADDRINUSE,
        Errno::ENOBUFS,
        Errno::EADDRNOTAVAIL,
        Errno::EINVAL,
        Errno::ENOPROTOOPT,
        Errno::ENODEV,
    ];
    let errno = error.raw_os_error().map(Errno::from_raw);
    errno.is_some_and(|errno| expected.contains(&errno))
}

fn join(listener: &UdpSocket, local: Local) -> io::Result<()> {
    match local.address {
        IpAddr::V4(address) => listener.join_multicast_v4(GROUP_V4, address),
        IpAddr::V6(_) => listener.join_multicast_v6(&GROUP_V6, local.index),
    }
}

/// `new_respond_socket`: sends on one interface.
fn sender(local: Local, port: u16) -> io::Result<UdpSocket> {
    let address = match local.address {
        IpAddr::V4(address) => SocketAddr::from((address, port)),
        IpAddr::V6(address) => SocketAddrV6::new(address, port, 0, local.index).into(),
    };
    let socket = bind(address, None)?;
    match local.address {
        IpAddr::V4(address) => {
            socket.set_multicast_if_v4(&address)?;
            socket.set_multicast_ttl_v4(255)?;
            socket.set_multicast_loop_v4(true)?;
        }
        IpAddr::V6(_) => {
            socket.set_multicast_if_v6(local.index)?;
            socket.set_multicast_hops_v6(255)?;
            socket.set_multicast_loop_v6(true)?;
        }
    }
    UdpSocket::from_std(socket.into())
}

/// The sockets of the announcement: one hears what other hosts multicast, and one for each
/// address sends, and hears what is sent to it alone.
pub struct Sockets {
    port: u16,
    start: Instant,
    listener: UdpSocket,
    /// Whether the listener hears IPv6.
    v6: bool,
    senders: Vec<(Local, UdpSocket)>,
    responder: Responder,
    buffer: Vec<u8>,
}

impl Sockets {
    /// Open the sockets on another port than that of mDNS, for a test.
    ///
    /// # Errors
    ///
    /// As [`Network::open`].
    pub fn open_on(interfaces: &Interfaces, versions: Versions, port: u16) -> io::Result<Self> {
        let locals = local_addresses(interfaces, versions)?;
        let v6 = versions != Versions::V4Only;
        let mut sockets = Self {
            port,
            start: Instant::now(),
            listener: listener(v6, port)?,
            v6,
            senders: vec![],
            responder: Responder::new(port, random),
            buffer: vec![0; MAX_PACKET + 1],
        };
        for local in locals {
            sockets.add(local)?;
        }
        Ok(sockets)
    }

    /// `add_interface`; whether it is used now.
    fn add(&mut self, local: Local) -> io::Result<bool> {
        let added = join(&self.listener, local).and_then(|()| {
            let socket = sender(local, self.port);
            if socket.is_err() {
                self.leave(local);
            }
            socket
        });
        match added {
            Ok(socket) => {
                self.senders.push((local, socket));
                Ok(true)
            }
            Err(error) if is_expected(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Leave the group. The system does so itself with an interface that is gone.
    fn leave(&self, local: Local) {
        drop(match local.address {
            IpAddr::V4(address) => self.listener.leave_multicast_v4(GROUP_V4, address),
            IpAddr::V6(_) => self.listener.leave_multicast_v6(&GROUP_V6, local.index),
        });
    }

    fn now(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn socket(&self, index: usize) -> Option<&UdpSocket> {
        match index.checked_sub(1) {
            None => Some(&self.listener),
            Some(index) => self.senders.get(index).map(|(_, socket)| socket),
        }
    }

    /// Send at once or not at all, as UDP does with a full buffer. An interface that is down
    /// does not keep the others from it.
    fn send(&mut self, packet: &Outgoing, to: To) {
        for data in packet.packets() {
            match to {
                To::One(address, index) => {
                    if let Some(socket) = self.socket(index) {
                        drop(SockRef::from(socket).send_to(&data, &address.into()));
                    }
                }
                To::All => {
                    for (local, socket) in &self.senders {
                        let group: SockAddr = match local.address {
                            IpAddr::V4(_) => SocketAddr::from((GROUP_V4, self.port)).into(),
                            IpAddr::V6(_) => {
                                SocketAddrV6::new(GROUP_V6, self.port, 0, local.index).into()
                            }
                        };
                        drop(SockRef::from(socket).send_to(&data, &group));
                    }
                }
            }
        }
        if to == To::All && packet.response {
            let now = self.now();
            self.responder.was_sent(&packet.answers, now);
            self.responder.was_sent(&packet.additionals, now);
        }
    }

    /// Answer until a packet comes in or the time is over.
    async fn step(&mut self, until: Instant) {
        let now = self.now();
        for (packet, to) in self.responder.due(now) {
            self.send(&packet, to);
        }
        let next = self.responder.next();
        let next = next.map(|next| self.start + Duration::from_millis(next));
        let wake = next.map_or(until, |next| next.min(until));
        let (listener, senders, buffer) = (&self.listener, &self.senders, &mut self.buffer);
        let receive = poll_fn(|context| {
            let sockets = std::iter::once(listener).chain(senders.iter().map(|(_, s)| s));
            for (index, socket) in sockets.enumerate() {
                let mut space = ReadBuf::new(buffer);
                if let Poll::Ready(from) = socket.poll_recv_from(context, &mut space) {
                    return Poll::Ready(from.map(|from| (space.filled().len(), from, index)));
                }
            }
            Poll::Pending
        });
        tokio::select! {
            received = receive => match received {
                Ok((length, from, index)) => {
                    let now = self.now();
                    let data = &self.buffer[..length];
                    for (packet, to) in self.responder.receive(data, (from, index), now) {
                        self.send(&packet, to);
                    }
                }
                Err(_) => tokio::time::sleep(ERROR_PAUSE).await,
            },
            () = tokio::time::sleep_until(wake) => {}
        }
    }

    /// `_async_broadcast_service`.
    async fn broadcast(&mut self, records: Vec<Record>, interval: Duration) {
        let packet = Outgoing {
            response: true,
            answers: records,
            ..Outgoing::default()
        };
        for repeat in 0..REPEATS {
            if repeat > 0 {
                self.serve(interval).await;
            }
            self.send(&packet, To::All);
        }
    }

    /// `async_check_service`: ask three times whether another host has the name, and take
    /// another one if so.
    async fn find_name(&mut self, service: &mut Service) -> io::Result<()> {
        self.responder.serve(None);
        self.responder.look_for(service);
        self.serve(Duration::from_millis(random(FIRST_PROBE.0, FIRST_PROBE.1)))
            .await;
        let wanted = service.instance.clone();
        let mut number = 2;
        let mut probes = 0;
        let mut next = Instant::now();
        while probes < REPEATS {
            if self.responder.is_taken(service) {
                service.instance = format!("{wanted}-{number}");
                if service.instance.len() > 63 {
                    return Err(io::Error::other("No free name for the service"));
                }
                number += 1;
                probes = 0;
                next = Instant::now();
            } else if next > Instant::now() {
                self.step(next).await;
            } else {
                let probe = probe(service);
                self.send(&probe, To::All);
                probes += 1;
                next += PROBE_INTERVAL;
            }
        }
        Ok(())
    }
}

/// `generate_service_query`: a question for the names and the name to claim.
pub(crate) fn probe(service: &Service) -> Outgoing {
    Outgoing {
        questions: vec![Question {
            name: service.kind.clone(),
            kind: PTR,
            class: CLASS_IN,
            unicast: true,
        }],
        authorities: vec![service.pointer()],
        ..Outgoing::default()
    }
}

/// The records of a withdrawal.
pub(crate) fn withdrawn(service: &Service) -> Vec<Record> {
    let records = service.records().into_iter();
    records.map(|record| Record { ttl: 0, ..record }).collect()
}

/// `new_listen_socket`.
fn listener(v6: bool, port: u16) -> io::Result<UdpSocket> {
    let address: IpAddr = if v6 {
        Ipv6Addr::UNSPECIFIED.into()
    } else {
        Ipv4Addr::UNSPECIFIED.into()
    };
    let socket = bind((address, port).into(), v6.then_some(false))?;
    UdpSocket::from_std(socket.into())
}

impl Network for Sockets {
    fn open(interfaces: &Interfaces, versions: Versions) -> io::Result<Self> {
        Self::open_on(interfaces, versions, PORT)
    }

    async fn register(&mut self, service: &mut Service) -> io::Result<()> {
        self.find_name(service).await?;
        self.responder.serve(Some(service.clone()));
        self.broadcast(service.records(), ANNOUNCE_INTERVAL).await;
        Ok(())
    }

    /// Keep the sockets of addresses that stay, and announce the service again if there are
    /// new ones.
    async fn set_interfaces(
        &mut self,
        interfaces: &Interfaces,
        versions: Versions,
    ) -> io::Result<()> {
        // zeroconf keeps what it has while there is no interface or no socket.
        let Ok(wanted) = local_addresses(interfaces, versions) else {
            return Ok(());
        };
        let mut kept: Vec<Local> = self.senders.iter().map(|(local, _)| *local).collect();
        kept.retain(|local| wanted.contains(local));
        if !self.v6 && wanted.iter().any(|local| local.address.is_ipv6()) {
            let Ok(new) = listener(true, self.port) else {
                return Ok(());
            };
            self.listener = new;
            self.v6 = true;
            for local in &kept {
                if let Err(error) = join(&self.listener, *local)
                    && !is_expected(&error)
                {
                    return Err(error);
                }
            }
        }
        for (local, _) in &self.senders {
            // Another address can share the interface of an IPv6 address.
            let shared = kept.iter().any(|other| {
                other.address.is_ipv6() && local.address.is_ipv6() && other.index == local.index
            });
            if !kept.contains(local) && !shared {
                self.leave(*local);
            }
        }
        self.senders.retain(|(local, _)| kept.contains(local));
        let mut added = false;
        for local in wanted {
            if !kept.contains(&local) {
                added |= self.add(local)?;
            }
        }
        if added && let Some(service) = self.responder.service().cloned() {
            self.broadcast(service.records(), ANNOUNCE_INTERVAL).await;
        }
        Ok(())
    }

    async fn update(&mut self, service: &Service) -> io::Result<()> {
        self.responder.serve(Some(service.clone()));
        self.broadcast(service.records(), ANNOUNCE_INTERVAL).await;
        Ok(())
    }

    async fn unregister(&mut self, service: &Service) -> io::Result<()> {
        self.responder.serve(None);
        self.broadcast(withdrawn(service), WITHDRAW_INTERVAL).await;
        Ok(())
    }

    async fn serve(&mut self, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            self.step(until).await;
        }
    }
}
