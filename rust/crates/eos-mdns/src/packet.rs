//! DNS packets: written with the name compression and the limits of zeroconf
//! (`_protocol/outgoing.py`), read from any host (`_protocol/incoming.py`).

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};

use crate::record::{A, AAAA, Data, PTR, Record, SRV, TXT};

/// A packet stays within this size, except for a single longer record.
const TYPICAL: usize = 1460;

/// No packet is longer, neither sent nor read.
pub(crate) const MAX_PACKET: usize = 8966;

const HEADER: usize = 12;
pub(crate) const CLASS_IN: u16 = 1;

/// The top bit of a class: a unique record, or a question for a unicast answer.
const TOP_BIT: u16 = 0x8000;

/// The flag of an answer.
const RESPONSE: u16 = 0x8000;

/// The flag of a query whose known answers go on in the next packet.
const TRUNCATED: u16 = 0x0200;

const AUTHORITATIVE: u16 = 0x0400;

/// A question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// The name asked for, with the final dot.
    pub name: String,
    /// The record type.
    pub kind: u16,
    /// The class. As zeroconf, the responder does not look at it: it answers a question of
    /// another class with its records of the class IN.
    pub class: u16,
    /// The asker prefers an answer by unicast.
    pub unicast: bool,
}

/// A packet to write.
#[derive(Default)]
pub(crate) struct Outgoing {
    pub response: bool,
    /// The identifier of the query this answers by unicast; such an answer does not mark
    /// unique records and repeats the questions without their mark.
    pub unicast: Option<u16>,
    pub questions: Vec<Question>,
    pub answers: Vec<Record>,
    pub authorities: Vec<Record>,
    pub additionals: Vec<Record>,
}

#[derive(Default)]
struct Writer {
    data: Vec<u8>,
    names: HashMap<String, usize>,
}

impl Writer {
    fn short(&mut self, value: u16) {
        self.data.extend(value.to_be_bytes());
    }

    /// A name; a part that was written before is a reference to it.
    fn name(&mut self, name: &str) {
        let mut rest = name.strip_suffix('.').unwrap_or(name);
        loop {
            if let Some(offset) = self.names.get(rest) {
                let offset = u16::try_from(*offset).unwrap_or(0);
                return self.short(offset | 0xC000);
            }
            let offset = self.data.len();
            if offset < 0x4000 {
                self.names.insert(rest.to_owned(), offset);
            }
            let (label, more) = rest.split_once('.').unwrap_or((rest, ""));
            self.data.push(u8::try_from(label.len()).unwrap_or(0));
            self.data.extend(label.as_bytes());
            if more.is_empty() {
                return self.data.push(0);
            }
            rest = more;
        }
    }

    fn question(&mut self, question: &Question, mark_unique: bool) {
        self.name(&question.name);
        self.short(question.kind);
        let unicast = question.unicast && mark_unique;
        self.short(question.class | if unicast { TOP_BIT } else { 0 });
    }

    fn record(&mut self, record: &Record, mark_unique: bool) {
        self.name(&record.name);
        self.short(record.data.kind());
        let unique = record.unique && mark_unique;
        self.short(CLASS_IN | if unique { TOP_BIT } else { 0 });
        self.data.extend(record.ttl.to_be_bytes());
        let length = self.data.len();
        self.short(0);
        match &record.data {
            Data::A(address) => self.data.extend(address.octets()),
            Data::Aaaa(address) => self.data.extend(address.octets()),
            Data::Ptr(name) => self.name(name),
            Data::Srv(priority, weight, port, server) => {
                for value in [priority, weight, port] {
                    self.short(*value);
                }
                self.name(server);
            }
            Data::Txt(text) => self.data.extend(text),
            Data::Nsec(kind) => {
                self.name(&record.name);
                let kind = kind % 256;
                let mut bits = vec![0; usize::from(kind / 8) + 1];
                bits[usize::from(kind / 8)] = 0x80 >> (kind % 8);
                self.data.push(0);
                self.data.push(u8::try_from(bits.len()).unwrap_or(0));
                self.data.extend(bits);
            }
        }
        let size = u16::try_from(self.data.len() - length - 2).unwrap_or(0);
        self.data[length..length + 2].copy_from_slice(&size.to_be_bytes());
    }

    /// Write what fits; whether it did. The first item of a packet may be longer.
    fn fits(&mut self, first: &mut bool, write: impl FnOnce(&mut Self)) -> bool {
        let start = self.data.len();
        write(self);
        let limit = if *first { MAX_PACKET } else { TYPICAL };
        *first = false;
        if self.data.len() <= limit {
            return true;
        }
        self.data.truncate(start);
        self.names.retain(|_, offset| *offset < start);
        false
    }
}

impl Outgoing {
    /// The packets: more than one if the records do not fit in the first.
    pub fn packets(&self) -> Vec<Vec<u8>> {
        let mark_unique = self.unicast.is_none();
        let sections = [&self.answers, &self.authorities, &self.additionals];
        let mut questions = self.questions.as_slice();
        let mut rest = sections.map(Vec::as_slice);
        let mut packets = Vec::new();
        loop {
            let mut writer = Writer::default();
            writer.data.resize(HEADER, 0);
            let mut first = true;
            let mut counts = [0_u16; 4];
            while let Some((question, more)) = questions.split_first()
                && writer.fits(&mut first, |writer| writer.question(question, mark_unique))
            {
                questions = more;
                counts[0] += 1;
            }
            for (records, count) in rest.iter_mut().zip(&mut counts[1..]) {
                while let Some((record, more)) = records.split_first()
                    && writer.fits(&mut first, |writer| writer.record(record, mark_unique))
                {
                    *records = more;
                    *count += 1;
                }
            }
            let more = !questions.is_empty() || rest.iter().any(|records| !records.is_empty());
            let mut flags = AUTHORITATIVE | if self.response { RESPONSE } else { 0 };
            if more && !self.response {
                flags |= TRUNCATED;
            }
            let head = [self.unicast.unwrap_or(0), flags].into_iter().chain(counts);
            for (place, value) in writer.data.as_chunks_mut::<2>().0.iter_mut().zip(head) {
                *place = value.to_be_bytes();
            }
            packets.push(writer.data);
            // Without progress a record is longer than any packet: it is left out.
            if !more || counts == [0; 4] {
                return packets;
            }
        }
    }
}

/// A packet of another host.
#[derive(Clone, Debug)]
pub struct Incoming {
    pub(crate) id: u16,
    pub(crate) response: bool,
    pub(crate) truncated: bool,
    pub(crate) questions: Vec<Question>,
    /// It holds records its sender is about to claim.
    pub(crate) probe: bool,
    /// The records of all sections of the types a service has.
    pub(crate) records: Vec<Record>,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let part = self.data.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(part)
    }

    fn short(&mut self) -> Option<u16> {
        let part = self.take(2)?;
        Some(u16::from_be_bytes([part[0], part[1]]))
    }

    /// A name with the final dot. References only lead backwards, so it ends.
    fn name(&mut self) -> Option<String> {
        let mut name = String::new();
        let mut end = None;
        let mut before = self.at;
        loop {
            let length = usize::from(self.take(1)?[0]);
            match length {
                0 => break,
                1..=0x3F => {
                    name.push_str(&String::from_utf8_lossy(self.take(length)?));
                    name.push('.');
                }
                0xC0.. => {
                    let offset = (length & 0x3F) << 8 | usize::from(self.take(1)?[0]);
                    end.get_or_insert(self.at);
                    if offset >= before {
                        return None;
                    }
                    before = offset;
                    self.at = offset;
                }
                _ => return None,
            }
            // RFC 1035 limits a name to 255 bytes; a replacement character has three.
            if name.len() > 1000 {
                return None;
            }
        }
        if let Some(end) = end {
            self.at = end;
        }
        Some(name)
    }

    fn question(&mut self) -> Option<Question> {
        let name = self.name()?;
        let kind = self.short()?;
        let class = self.short()?;
        Some(Question {
            name,
            kind,
            class: class & !TOP_BIT,
            unicast: class & TOP_BIT != 0,
        })
    }

    /// The next record; `Some(None)` for one of another type or class, or a wrong one.
    fn record(&mut self) -> Option<Option<Record>> {
        let name = self.name()?;
        let kind = self.short()?;
        let class = self.short()?;
        let ttl = u32::from(self.short()?) << 16 | u32::from(self.short()?);
        let length = usize::from(self.short()?);
        let end = self.at + length;
        if end > self.data.len() {
            return None;
        }
        let data = self.data(kind, length).filter(|_| self.at == end);
        self.at = end;
        Some(
            data.filter(|_| class & !TOP_BIT == CLASS_IN)
                .map(|data| Record {
                    name,
                    unique: class & TOP_BIT != 0,
                    ttl,
                    data,
                }),
        )
    }

    fn data(&mut self, kind: u16, length: usize) -> Option<Data> {
        Some(match kind {
            A => Data::A(Ipv4Addr::from(<[u8; 4]>::try_from(self.take(4)?).ok()?)),
            AAAA => Data::Aaaa(Ipv6Addr::from(<[u8; 16]>::try_from(self.take(16)?).ok()?)),
            PTR => Data::Ptr(self.name()?),
            SRV => Data::Srv(self.short()?, self.short()?, self.short()?, self.name()?),
            TXT => Data::Txt(self.take(length)?.to_vec()),
            _ => return None,
        })
    }
}

impl Incoming {
    /// Read a packet, `None` for one that is none. A wrong record ends the reading.
    #[must_use]
    pub fn read(data: &[u8]) -> Option<Self> {
        if data.len() > MAX_PACKET {
            return None;
        }
        let mut reader = Reader { data, at: 0 };
        let id = reader.short()?;
        let flags = reader.short()?;
        let counts = [
            reader.short()?,
            reader.short()?,
            reader.short()?,
            reader.short()?,
        ];
        let questions = (0..counts[0])
            .map(|_| reader.question())
            .collect::<Option<Vec<_>>>()?;
        let mut records = Vec::new();
        for _ in 0..counts[1..].iter().map(|count| u32::from(*count)).sum() {
            match reader.record() {
                Some(record) => records.extend(record),
                None => break,
            }
        }
        Some(Self {
            id,
            response: flags & RESPONSE != 0,
            truncated: flags & TRUNCATED != 0,
            questions,
            probe: counts[2] > 0,
            records,
        })
    }
}
