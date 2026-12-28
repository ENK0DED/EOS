//! The rules of zeroconf 0.154.1 for answers to other hosts, without a socket: which records
//! go out, to whom and when (`_listener.py`, `_handlers/query_handler.py`,
//! `_handlers/multicast_outgoing_queue.py`). Times are milliseconds of any clock.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};

use crate::packet::{Incoming, Outgoing, Question};
use crate::record::{A, AAAA, Answer, Data, NSEC, Record, SRV, Service, same_name};

/// The port of mDNS; a query from another one is from a plain DNS client.
pub(crate) const PORT: u16 = 5353;

/// Milliseconds in which a packet with the same content is not read again.
const SAME_PACKET: u64 = 800;

/// Packets remembered for this.
const RECENT_PACKETS: usize = 16;

/// Milliseconds to wait for the rest of a query that comes in parts.
const PARTS_DELAY: (u64, u64) = (400, 500);

/// Parts kept of a query, and hosts whose queries are kept.
const MAX_PARTS: usize = 16;
const MAX_HOSTS: usize = 512;

/// Milliseconds an answer waits for others to go out with it.
const ANSWER_DELAY: (u64, u64) = (20, 120);

/// Milliseconds before a record is multicast again.
const ONE_SECOND: u64 = 1000;

/// Names of other instances kept while looking for a free one.
const MAX_NAMES: usize = 1000;

/// Where a packet goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum To {
    /// To every host, on every interface.
    All,
    /// To one host, through the socket its query came in.
    One(SocketAddr, usize),
}

/// The answers to a query by the way they go out.
#[derive(Debug, Default)]
pub(crate) struct Reply {
    pub unicast: Vec<Answer>,
    pub now: Vec<Answer>,
    pub aggregate: Vec<Answer>,
    pub after_a_second: Vec<Answer>,
}

/// Add an answer, or replace the same one.
fn add(answers: &mut Vec<Answer>, answer: Answer) {
    match answers
        .iter_mut()
        .find(|(record, _)| record.same(&answer.0))
    {
        Some(same) => *same = answer,
        None => answers.push(answer),
    }
}

/// `_add_answers_additionals`: names together, no record twice.
fn outgoing(mut answers: Vec<Answer>) -> Outgoing {
    answers.sort_by(|(a, _), (b, _)| a.name.cmp(&b.name));
    let mut additionals: Vec<Record> = Vec::new();
    for record in answers.iter().flat_map(|(_, more)| more) {
        let sent = answers.iter().map(|(record, _)| record);
        if !sent.chain(&additionals).any(|other| other.same(record)) {
            additionals.push(record.clone());
        }
    }
    Outgoing {
        response: true,
        answers: answers.into_iter().map(|(record, _)| record).collect(),
        additionals,
        ..Outgoing::default()
    }
}

struct Group {
    after: u64,
    before: u64,
    answers: Vec<Answer>,
}

/// `MulticastOutgoingQueue`: answers that wait for others.
struct Queue {
    /// Added to every delay.
    extra: u64,
    /// The longest time answers wait for others.
    longest: u64,
    groups: VecDeque<Group>,
    wake: Option<u64>,
}

impl Queue {
    fn new(extra: u64, longest: u64) -> Self {
        Self {
            extra,
            longest,
            groups: VecDeque::new(),
            wake: None,
        }
    }

    /// `asked`: when the query came in; `now` is later if it came in parts.
    fn add(&mut self, asked: u64, now: u64, random: u64, answers: Vec<Answer>) {
        let delay = random + self.extra;
        let after = asked + delay;
        if let Some(last) = self.groups.back_mut() {
            if after <= last.after {
                for answer in answers {
                    add(&mut last.answers, answer);
                }
                return;
            }
        } else {
            self.wake = Some(now + delay);
        }
        self.groups.push_back(Group {
            after,
            before: asked + self.longest + self.extra,
            answers,
        });
    }

    /// The answers to send now.
    fn ready(&mut self, now: u64) -> Vec<Answer> {
        if self.wake.is_none_or(|wake| wake > now) {
            return vec![];
        }
        if let Some(first) = self.groups.front()
            && self.groups.len() > 1
            && first.before > now
        {
            self.wake = Some(first.before);
            return vec![];
        }
        let mut answers = Vec::new();
        while self.groups.front().is_some_and(|group| group.after <= now) {
            for answer in self.groups.pop_front().into_iter().flat_map(|g| g.answers) {
                add(&mut answers, answer);
            }
        }
        for group in &mut self.groups {
            let sent = |record: &Record| answers.iter().any(|(other, _)| other.same(record));
            group.answers.retain(|(record, _)| !sent(record));
        }
        self.wake = self.groups.front().map(|group| group.after);
        answers
    }
}

/// A query that comes in parts.
struct Parts {
    host: IpAddr,
    from: (SocketAddr, usize),
    since: u64,
    due: u64,
    packets: Vec<(Vec<u8>, Incoming)>,
}

/// Answers other hosts about a service.
pub(crate) struct Responder {
    /// The port of mDNS, or another one in a test.
    port: u16,
    service: Option<Service>,
    /// The records that were multicast, and when.
    sent: Vec<(Record, u64)>,
    /// The type and the beginning of the name a free one is looked for.
    wanted: Option<(String, String)>,
    /// Names of other instances with that beginning.
    taken: Vec<String>,
    recent: VecDeque<(Vec<u8>, u64)>,
    parts: VecDeque<Parts>,
    queue: Queue,
    delayed: Queue,
    random: fn(u64, u64) -> u64,
}

impl Responder {
    /// `random` gives a number between two others, both included.
    pub fn new(port: u16, random: fn(u64, u64) -> u64) -> Self {
        Self {
            port,
            service: None,
            sent: vec![],
            wanted: None,
            taken: vec![],
            recent: VecDeque::new(),
            parts: VecDeque::new(),
            queue: Queue::new(0, 500),
            delayed: Queue::new(ONE_SECOND, 200),
            random,
        }
    }

    /// Answer for this service from now on, or no longer. What waits for a withdrawn service
    /// is dropped: it would undo the withdrawal.
    pub fn serve(&mut self, service: Option<Service>) {
        if service.is_none() {
            self.parts.clear();
            self.queue = Queue::new(0, 500);
            self.delayed = Queue::new(ONE_SECOND, 200);
        }
        self.wanted = None;
        self.taken.clear();
        self.service = service;
    }

    pub fn service(&self) -> Option<&Service> {
        self.service.as_ref()
    }

    /// Note the names of other instances that begin with the one of this service.
    pub fn look_for(&mut self, service: &Service) {
        self.wanted = Some((service.kind.clone(), service.instance.to_lowercase()));
    }

    /// Whether another host has the name of this service.
    pub fn is_taken(&self, service: &Service) -> bool {
        let name = service.name();
        self.taken.iter().any(|taken| same_name(taken, &name))
    }

    /// Note that records were multicast.
    pub fn was_sent(&mut self, records: &[Record], now: u64) {
        self.sent
            .retain(|(record, at)| now.saturating_sub(*at) < u64::from(record.ttl) * 1000);
        for record in records {
            match self.sent.iter_mut().find(|(other, _)| other.same(record)) {
                Some(sent) => *sent = (record.clone(), now),
                None => self.sent.push((record.clone(), now)),
            }
        }
    }

    fn sent_at(&self, record: &Record) -> Option<u64> {
        let sent = self.sent.iter().find(|(other, _)| other.same(record));
        sent.map(|(_, at)| *at)
    }

    /// Read a packet that came in through a socket; the packets to send at once.
    pub fn receive(
        &mut self,
        data: &[u8],
        from: (SocketAddr, usize),
        now: u64,
    ) -> Vec<(Outgoing, To)> {
        let seen = self.recent.iter().position(|(other, _)| other == data);
        if seen.is_some_and(|at| now < self.recent[at].1 + SAME_PACKET) {
            return vec![];
        }
        let Some(packet) = Incoming::read(data) else {
            return vec![];
        };
        if !packet.questions.iter().any(|question| question.unicast) {
            match seen {
                Some(at) => drop(self.recent.remove(at)),
                None if self.recent.len() >= RECENT_PACKETS => drop(self.recent.pop_front()),
                None => {}
            }
            self.recent.push_back((data.to_vec(), now));
        }
        if packet.response {
            self.note_names(&packet);
            return vec![];
        }
        if self.service.is_none() {
            return vec![];
        }
        let host = from.0.ip();
        let known = self.parts.iter().position(|parts| parts.host == host);
        if packet.truncated {
            self.keep(known, data, packet, from, now);
            return vec![];
        }
        let before = known.and_then(|at| self.parts.remove(at));
        let (since, mut packets) = before.map_or((now, vec![]), |parts| {
            let packets = parts.packets.into_iter().map(|(_, packet)| packet);
            (parts.since, packets.collect())
        });
        packets.push(packet);
        self.respond(&packets, from, since, now)
    }

    fn note_names(&mut self, packet: &Incoming) {
        let Some((kind, beginning)) = &self.wanted else {
            return;
        };
        for record in &packet.records {
            let Data::Ptr(name) = &record.data else {
                continue;
            };
            if !same_name(&record.name, kind) || !name.to_lowercase().starts_with(beginning) {
                continue;
            }
            self.taken.retain(|taken| !same_name(taken, name));
            if record.ttl > 0 && self.taken.len() < MAX_NAMES {
                self.taken.push(name.clone());
            }
        }
    }

    /// `handle_query_or_defer`: a query goes on in another packet.
    fn keep(
        &mut self,
        known: Option<usize>,
        data: &[u8],
        packet: Incoming,
        from: (SocketAddr, usize),
        now: u64,
    ) {
        let due = now + (self.random)(PARTS_DELAY.0, PARTS_DELAY.1);
        if let Some(parts) = known.and_then(|at| self.parts.get_mut(at)) {
            if parts.packets.len() < MAX_PARTS
                && !parts.packets.iter().any(|(other, _)| other == data)
            {
                parts.packets.push((data.to_vec(), packet));
                if due < parts.since + PARTS_DELAY.1 {
                    parts.due = due;
                    parts.from = from;
                }
            }
            return;
        }
        if self.parts.len() >= MAX_HOSTS {
            self.parts.pop_front();
        }
        self.parts.push_back(Parts {
            host: from.0.ip(),
            from,
            since: now,
            due,
            packets: vec![(data.to_vec(), packet)],
        });
    }

    /// `handle_assembled_query`.
    fn respond(
        &mut self,
        packets: &[Incoming],
        from: (SocketAddr, usize),
        asked: u64,
        now: u64,
    ) -> Vec<(Outgoing, To)> {
        let legacy = from.0.port() != self.port;
        let Some(reply) = self.reply(packets, legacy, now) else {
            return vec![];
        };
        let mut sending = Vec::new();
        if !reply.unicast.is_empty() {
            let first = &packets[0];
            let answer = Outgoing {
                unicast: Some(first.id),
                questions: if legacy {
                    first.questions.clone()
                } else {
                    vec![]
                },
                ..outgoing(reply.unicast)
            };
            sending.push((answer, To::One(from.0, from.1)));
        }
        if !reply.now.is_empty() {
            sending.push((outgoing(reply.now), To::All));
        }
        if !reply.aggregate.is_empty() {
            let random = (self.random)(ANSWER_DELAY.0, ANSWER_DELAY.1);
            self.queue.add(asked, now, random, reply.aggregate);
        }
        if !reply.after_a_second.is_empty() {
            let random = (self.random)(ANSWER_DELAY.0, ANSWER_DELAY.1);
            self.delayed.add(asked, now, random, reply.after_a_second);
        }
        sending
    }

    /// `QueryHandler.async_response`: the answers to a query, `None` if it is not about the
    /// service. `legacy`: from a plain DNS client, which reads no multicast.
    pub fn reply(&self, packets: &[Incoming], legacy: bool, now: u64) -> Option<Reply> {
        let service = self.service.as_ref()?;
        let probe = packets.iter().any(|packet| packet.probe);
        let known: Vec<&Record> = packets
            .iter()
            .filter(|packet| !packet.probe)
            .flat_map(|packet| &packet.records)
            .collect();
        let is_known = |record: &Record| {
            let known = known.iter().rev().find(|other| other.same(record));
            known.is_some_and(|other| u64::from(other.ttl) * 2 > u64::from(record.ttl))
        };
        let single = match packets.first()?.questions.as_slice() {
            [Question { kind, .. }] => matches!(*kind, A | AAAA | SRV | NSEC),
            _ => false,
        };
        let mut reply = None;
        for question in packets.iter().flat_map(|packet| &packet.questions) {
            let Some(answers) = service.answers(&question.name, question.kind, is_known) else {
                continue;
            };
            let reply = reply.get_or_insert_with(Reply::default);
            for answer in answers {
                let sent = self.sent_at(&answer.0);
                if question.unicast && !legacy {
                    let quarter = u64::from(answer.0.ttl) * 250;
                    let recent = sent.is_some_and(|at| at + quarter > now);
                    if probe || recent {
                        add(&mut reply.unicast, answer.clone());
                    }
                    if !recent {
                        add(&mut reply.now, answer);
                    }
                    continue;
                }
                if legacy {
                    add(&mut reply.unicast, answer.clone());
                }
                let way = if probe {
                    &mut reply.now
                } else if sent.is_some_and(|at| now.saturating_sub(at) < ONE_SECOND) {
                    &mut reply.after_a_second
                } else if single {
                    &mut reply.now
                } else {
                    &mut reply.aggregate
                };
                add(way, answer);
            }
        }
        reply
    }

    /// The packets whose time has come.
    pub fn due(&mut self, now: u64) -> Vec<(Outgoing, To)> {
        let mut sending = Vec::new();
        while let Some(at) = self.parts.iter().position(|parts| parts.due <= now) {
            if let Some(parts) = self.parts.remove(at) {
                let packets: Vec<_> = parts.packets.into_iter().map(|(_, p)| p).collect();
                sending.extend(self.respond(&packets, parts.from, parts.since, now));
            }
        }
        for queue in [&mut self.queue, &mut self.delayed] {
            let answers = queue.ready(now);
            if !answers.is_empty() {
                sending.push((outgoing(answers), To::All));
            }
        }
        sending
    }

    /// When to ask for them again.
    pub fn next(&self) -> Option<u64> {
        let parts = self.parts.iter().map(|parts| parts.due);
        parts.chain(self.queue.wake).chain(self.delayed.wake).min()
    }
}
