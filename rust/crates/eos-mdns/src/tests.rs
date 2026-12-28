//! Packets, answers and their timing. No socket is opened here.

use std::cmp::Ordering;
use std::net::SocketAddr;

use eos_parity::{Case, Map, Report, Value};

use crate::announcement::{Settings, service};
use crate::network::{probe, withdrawn};
use crate::packet::{CLASS_IN, Incoming, Outgoing, Question};
use crate::record::{A, AAAA, Answer, Data, NSEC, PTR, Record, SRV, Service, TXT};
use crate::responder::{Responder, To};

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

/// The service of a recorded call. The version is that of the recording.
fn described(service_: &Value) -> Service {
    let item = |map: &Map, key: &str| map[key].clone();
    let map = service_.as_map().unwrap();
    let settings = item(map, "settings");
    let settings = settings.as_map().unwrap();
    let port = |key| u16::try_from(settings[key].as_i64().unwrap()).unwrap();
    let addresses = map["addresses"].as_list().unwrap().iter();
    service(
        &Settings {
            enabled: true,
            host: "0.0.0.0".to_owned(),
            mdns_host: None,
            port: port("port"),
            eosdash_port: (settings["startup_eosdash"] == Value::Bool(true))
                .then(|| port("eosdash_port")),
            version: "0.4.2.dev2612280362093933".to_owned(),
            data_folder: "unused".into(),
        },
        text(&map["instance_id"]),
        addresses.map(|item| text(item).parse().unwrap()).collect(),
        text(&map["hostname"]),
    )
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn response(answers: Vec<Record>) -> Outgoing {
    Outgoing {
        response: true,
        answers,
        ..Outgoing::default()
    }
}

#[test]
fn packets() {
    let case = Case::load("mdns/packets").unwrap();
    let mut report = Report::new();
    for call in &case.calls {
        let service = described(&call.args()["service"]);
        let packets = |out: Outgoing| Value::list(out.packets().iter().map(|data| hex(data)));
        let result = Value::map([
            ("probe", packets(probe(&service))),
            ("announcement", packets(response(service.records()))),
            ("goodbye", packets(response(withdrawn(&service)))),
        ]);
        report.add(call.compare_result(result));
    }
    report.finish();
}

/// A record as the recorder shows it.
fn shown(record: &Record) -> Value {
    let (kind, data) = match &record.data {
        Data::A(address) => ("A", address.to_string().into()),
        Data::Aaaa(address) => ("AAAA", address.to_string().into()),
        Data::Ptr(name) => ("PTR", name.as_str().into()),
        Data::Srv(priority, weight, port, server) => {
            let numbers = [priority, weight, port].map(|n| Value::Int(i64::from(*n)));
            let mut data = numbers.to_vec();
            data.push(server.as_str().into());
            ("SRV", Value::List(data))
        }
        Data::Txt(data) => ("TXT", hex(data).into()),
        Data::Nsec(kind) => {
            let kinds = Value::List(vec![Value::Int(i64::from(*kind))]);
            (
                "NSEC",
                Value::List(vec![record.name.as_str().into(), kinds]),
            )
        }
    };
    Value::List(vec![
        record.name.as_str().into(),
        kind.into(),
        record.unique.into(),
        Value::Int(i64::from(record.ttl)),
        data,
    ])
}

/// The order of Python for lists.
fn order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::List(a), Value::List(b)) => {
            let first = a.iter().zip(b).map(|(a, b)| order(a, b));
            let different = first.into_iter().find(|order| order.is_ne());
            different.unwrap_or_else(|| a.len().cmp(&b.len()))
        }
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        (Value::Int(a), Value::Int(b)) => a.cmp(b),
        (a, b) => text(a).cmp(text(b)),
    }
}

fn sorted(mut values: Vec<Value>) -> Value {
    values.sort_by(order);
    Value::List(values)
}

fn shown_answers(answers: &[Answer]) -> Value {
    let answers = answers.iter().map(|(record, more)| {
        let more = sorted(more.iter().map(shown).collect());
        Value::List(vec![shown(record), more])
    });
    sorted(answers.collect())
}

fn shortest(from: u64, _: u64) -> u64 {
    from
}

fn responder(service: Service) -> Responder {
    let mut responder = Responder::new(5353, shortest);
    responder.serve(Some(service));
    responder
}

#[test]
fn answers() {
    let case = Case::load("mdns/answers").unwrap();
    let mut report = Report::new();
    for call in &case.calls {
        let service = described(&call.args()["service"]);
        let mut responder = responder(service.clone());
        let now = 10_000_000;
        if let Ok(before) = call.args()["sent_before"].as_i64() {
            responder.was_sent(&service.records(), now - u64::try_from(before).unwrap());
        }
        let query = Incoming::read(&unhex(text(&call.args()["query"]))).unwrap();
        let legacy = call.args()["legacy"] == Value::Bool(true);
        let reply = responder.reply(&[query], legacy, now);
        let result = reply.map_or(Value::Null, |reply| {
            Value::map([
                ("ucast", shown_answers(&reply.unicast)),
                ("mcast_now", shown_answers(&reply.now)),
                ("mcast_aggregate", shown_answers(&reply.aggregate)),
                (
                    "mcast_aggregate_last_second",
                    shown_answers(&reply.after_a_second),
                ),
            ])
        });
        report.add(call.compare_result(result));
    }
    report.finish();
}

/// The bytes of the answer to a plain DNS client, with the question as it was asked.
#[test]
fn replies_to_dns_clients() {
    let case = Case::load("mdns/unicast_reply").unwrap();
    let mut report = Report::new();
    let client = (SocketAddr::from(([192, 0, 2, 9], 40000)), 0);
    for call in &case.calls {
        let mut responder = responder(described(&call.args()["service"]));
        let sent = responder.receive(&unhex(text(&call.args()["query"])), client, 1000);
        let (answer, to) = &sent[0];
        assert_eq!(*to, To::One(client.0, 0));
        let packets = answer.packets();
        report.add(call.compare_result(Value::list(packets.iter().map(|bytes| hex(bytes)))));
    }
    report.finish();
}

fn example() -> Service {
    Service {
        kind: "_eos._tcp.local.".to_owned(),
        instance: "EOS".to_owned(),
        server: "eos.local.".to_owned(),
        port: 8503,
        properties: vec![("path".to_owned(), "/v1".to_owned())],
        addresses: vec!["192.0.2.1".parse().unwrap()],
    }
}

fn query(questions: &[(&str, u16, bool)]) -> Outgoing {
    let questions = questions.iter().map(|(name, kind, unicast)| Question {
        name: (*name).to_owned(),
        kind: *kind,
        class: CLASS_IN,
        unicast: *unicast,
    });
    Outgoing {
        questions: questions.collect(),
        ..Outgoing::default()
    }
}

const HOST: (SocketAddr, usize) = (
    SocketAddr::V4(std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::new(192, 0, 2, 9),
        5353,
    )),
    0,
);

fn kinds(records: &[Record]) -> Vec<u16> {
    records.iter().map(|record| record.data.kind()).collect()
}

#[test]
fn answers_wait_for_others_and_a_second_for_the_same() {
    let mut responder = responder(example());
    let ptr = query(&[("_eos._tcp.local.", PTR, false)])
        .packets()
        .remove(0);
    let txt = query(&[("EOS._eos._tcp.local.", TXT, false)]).packets();
    assert!(responder.receive(&ptr, HOST, 1000).is_empty());
    assert_eq!(responder.next(), Some(1020));
    // The same packet again is not read, another question goes out with the first.
    assert!(responder.receive(&ptr, HOST, 1001).is_empty());
    assert!(responder.receive(&txt[0], HOST, 1000).is_empty());
    assert!(responder.due(1019).is_empty());
    let sent = responder.due(1020);
    let [(packet, To::All)] = sent.as_slice() else {
        panic!("one packet for all");
    };
    // Sorted by name, and no record twice.
    assert_eq!(kinds(&packet.answers), [TXT, PTR]);
    assert_eq!(kinds(&packet.additionals), [SRV, A, NSEC]);
    assert_eq!(responder.next(), None);
    // Within a second it waits for one.
    responder.was_sent(&packet.answers, 1020);
    assert!(responder.receive(&ptr, HOST, 1900).is_empty());
    assert_eq!(responder.next(), Some(2920));
    assert_eq!(kinds(&responder.due(2920)[0].0.answers), [PTR]);
    // Later ones go out together when the first has waited for 500 ms.
    let any = query(&[("EOS._eos._tcp.local.", 255, false)]).packets();
    assert!(responder.receive(&ptr, HOST, 5000).is_empty());
    assert!(responder.receive(&any[0], HOST, 5010).is_empty());
    assert!(responder.due(5020).is_empty());
    assert_eq!(responder.next(), Some(5500));
    let sent = responder.due(5500);
    assert_eq!(sent.len(), 1);
    assert_eq!(kinds(&sent[0].0.answers), [SRV, TXT, PTR]);
    // Nothing follows a withdrawal.
    assert!(responder.receive(&ptr, HOST, 9000).is_empty());
    responder.serve(None);
    assert_eq!(responder.next(), None);
    assert!(responder.receive(&txt[0], HOST, 9900).is_empty());
    assert_eq!(responder.next(), None);
}

#[test]
fn single_answers_and_other_ports() {
    let mut responder = responder(example());
    let address = query(&[("EOS.local.", A, false)]).packets();
    let sent = responder.receive(&address[0], HOST, 1000);
    assert_eq!(sent.len(), 1);
    assert_eq!((kinds(&sent[0].0.answers), sent[0].1), (vec![A], To::All));
    // A plain DNS client gets its identifier and question back.
    let from = (SocketAddr::from(([192, 0, 2, 9], 40000)), 2);
    let mut asked = query(&[("eos.local.", AAAA, false)]).packets().remove(0);
    asked[1] = 7;
    let sent = responder.receive(&asked, from, 1000);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].1, To::One(from.0, 2));
    assert_eq!(kinds(&sent[0].0.answers), [NSEC]);
    let packet = Incoming::read(&sent[0].0.packets()[0]).unwrap();
    assert_eq!((packet.id, packet.response), (7, true));
    assert_eq!(packet.questions[0].name, "eos.local.");
    assert_eq!(sent[1].1, To::All);
}

#[test]
fn a_query_in_parts_is_answered_as_one() {
    let mut service = example();
    let mut responder = responder(service.clone());
    let mut first = query(&[("_eos._tcp.local.", PTR, false)])
        .packets()
        .remove(0);
    first[2] |= 0x02;
    assert!(responder.receive(&first, HOST, 1000).is_empty());
    assert_eq!(responder.next(), Some(1400));
    // The known answer in the second part leaves nothing to say.
    let known = Outgoing {
        answers: vec![service.pointer()],
        ..Outgoing::default()
    };
    assert!(
        responder
            .receive(&known.packets()[0], HOST, 1100)
            .is_empty()
    );
    assert_eq!(responder.next(), None);
    // Without a second part the first is answered after a while, of another service.
    service.port = 1;
    responder.serve(Some(service));
    assert!(responder.receive(&first, HOST, 2000).is_empty());
    assert!(responder.due(2399).is_empty());
    assert!(responder.due(2400).is_empty());
    assert_eq!(responder.next(), Some(2420));
    responder.serve(None);
    // Only the last hosts are kept.
    responder.serve(Some(example()));
    for host in 0..2000_u32 {
        let from = SocketAddr::from((std::net::Ipv4Addr::from(host), 40000));
        let now = 10_000 + u64::from(host) * 1000;
        assert!(responder.receive(&first, (from, 0), now).is_empty());
    }
    let sent = responder.due(u64::from(u32::MAX));
    let alone = sent.iter().filter(|(_, to)| *to != To::All);
    assert_eq!(alone.count(), 512);
}

#[test]
fn names_of_other_hosts() {
    let service = example();
    let mut responder = Responder::new(5353, shortest);
    responder.look_for(&service);
    let mut other = service.clone();
    let hear = |responder: &mut Responder, service: &Service, ttl| {
        let record = Record {
            ttl,
            ..service.pointer()
        };
        responder.receive(&response(vec![record]).packets()[0], HOST, 1);
    };
    other.instance = "EOS-2".to_owned();
    hear(&mut responder, &other, 4500);
    assert!(!responder.is_taken(&service));
    assert!(responder.is_taken(&other));
    other.instance = "eos".to_owned();
    hear(&mut responder, &other, 4500);
    assert!(responder.is_taken(&service));
    hear(&mut responder, &other, 0);
    assert!(!responder.is_taken(&service));
}

#[test]
fn wrong_packets_are_not_read() {
    let good = response(example().records()).packets().remove(0);
    let read = Incoming::read(&good).unwrap();
    // zeroconf's NSEC record is not needed.
    assert_eq!(kinds(&read.records), [PTR, SRV, TXT, A]);
    assert_eq!(read.records[1], example().service());
    for length in 0..good.len() {
        if let Some(read) = Incoming::read(&good[..length]) {
            assert!(read.records.len() <= 4);
        }
    }
    for at in 0..good.len() {
        for value in [0, 1, 0x3F, 0x40, 0xC0, 0xFF] {
            let mut bad = good.clone();
            bad[at] = value;
            drop(Incoming::read(&bad));
        }
    }
    // A name that refers to itself.
    let mut endless = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    endless.extend([0xC0, 12, 0, 1, 0, 1]);
    assert!(Incoming::read(&endless).is_none());
    assert!(Incoming::read(&vec![0; 9000]).is_none());
}
