//! The sockets, on the loopback interface and on another port than that of mDNS: no packet
//! leaves this host and none reaches its mDNS services.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use eos_mdns::{Interfaces, Network, Service, Sockets, Versions};

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);

fn open(address: Ipv4Addr, port: u16) -> Sockets {
    let interfaces = Interfaces::Of(vec![address.into()]);
    Sockets::open_on(&interfaces, Versions::V4Only, port).unwrap()
}

fn service(port: u16, address: Ipv4Addr) -> Service {
    Service {
        kind: "_eos-test._tcp.local.".to_owned(),
        instance: "EOS".to_owned(),
        server: format!("eos-{port}.local."),
        port,
        properties: vec![("path".to_owned(), "/v1".to_owned())],
        addresses: vec![address.into()],
    }
}

/// What a host hears, which asks from another port as plain DNS clients do.
struct Client(UdpSocket);

impl Client {
    fn new() -> Self {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let socket = socket2::Socket::from(socket);
        socket.set_multicast_if_v4(&Ipv4Addr::LOCALHOST).unwrap();
        socket.set_nonblocking(true).unwrap();
        Self(socket.into())
    }

    /// Ask all hosts for the services of the type.
    fn ask(&self, id: u8, port: u16) {
        let mut query = vec![0, id, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in ["_eos-test", "_tcp", "local"] {
            query.push(u8::try_from(label.len()).unwrap());
            query.extend(label.as_bytes());
        }
        query.extend([0, 0, 12, 0, 1]);
        let group = SocketAddr::from((GROUP, port));
        self.0.send_to(&query, group).unwrap();
    }

    /// The answers that came in, by sender.
    fn heard(&self) -> Vec<(SocketAddr, Vec<u8>)> {
        let mut heard = Vec::new();
        let mut buffer = [0; 9000];
        while let Ok((length, from)) = self.0.recv_from(&mut buffer) {
            heard.push((from, buffer[..length].to_vec()));
        }
        heard
    }
}

fn contains(data: &[u8], text: &str) -> bool {
    data.windows(text.len()).any(|part| part == text.as_bytes())
}

#[test]
fn two_hosts_with_the_same_name() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let free = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let (one, two) = (Ipv4Addr::LOCALHOST, Ipv4Addr::new(127, 0, 0, 2));
        let mut first = open(one, port);
        let mut second = open(two, port);
        let mut mine = service(1, one);
        let started = Instant::now();
        first.register(&mut mine).await.unwrap();
        // Three probes and three announcements.
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(150 + 2 * 500 + 2 * 225),
            "{took:?}"
        );
        assert_eq!(mine.instance, "EOS");
        let mut other = service(2, two);
        tokio::select! {
            done = second.register(&mut other) => done.unwrap(),
            () = first.serve(Duration::from_secs(20)) => panic!("not registered"),
        }
        assert_eq!(other.instance, "EOS-2");

        let client = Client::new();
        client.ask(9, port);
        tokio::join!(
            first.serve(Duration::from_millis(300)),
            second.serve(Duration::from_millis(300)),
        );
        let heard = client.heard();
        assert_eq!(heard.len(), 2, "one answer of each: {heard:?}");
        for (_, answer) in &heard {
            assert_eq!(answer[..2], [0, 9], "the identifier of the question");
            assert!(contains(answer, "EOS"));
        }

        // Withdrawn within the time a stop waits, and silent afterwards.
        let started = Instant::now();
        first.unregister(&mine).await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        // The same packet would be ignored for a while.
        client.ask(10, port);
        tokio::join!(
            first.serve(Duration::from_millis(300)),
            second.serve(Duration::from_millis(300)),
        );
        let heard = client.heard();
        assert_eq!(heard.len(), 1);
        assert!(contains(&heard[0].1, "EOS-2"));

        // Another address, another socket.
        let both = Interfaces::Of(vec![one.into(), two.into()]);
        second
            .set_interfaces(&both, Versions::V4Only)
            .await
            .unwrap();
        drop(second);
        // Every socket is closed: the port can be taken without sharing it.
        drop(first);
        UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    });
}

#[test]
fn an_address_without_an_interface_is_no_error() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        // Only the listener is open.
        let free = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        drop(open(Ipv4Addr::new(192, 0, 2, 1), port));
        // An IPv6 address has to belong to an interface.
        let foreign = Interfaces::Of(vec!["2001:db8::1".parse().unwrap()]);
        assert!(Sockets::open_on(&foreign, Versions::V6Only, port).is_err());
    });
}
