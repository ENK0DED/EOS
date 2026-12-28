//! The DNS records of a service, as zeroconf 0.154.1 builds them (`zeroconf/_dns.py`,
//! `zeroconf/_services/info.py`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Record types.
pub(crate) const A: u16 = 1;
pub(crate) const PTR: u16 = 12;
pub(crate) const TXT: u16 = 16;
pub(crate) const AAAA: u16 = 28;
pub(crate) const SRV: u16 = 33;
pub(crate) const NSEC: u16 = 47;
pub(crate) const ANY: u16 = 255;

/// Seconds other hosts keep records with a host name or address.
const HOST_TTL: u32 = 120;

/// Seconds other hosts keep the other records.
const OTHER_TTL: u32 = 4500;

/// An answer with the records its reader asks for next.
pub(crate) type Answer = (Record, Vec<Record>);

/// The question for the service types on the network (RFC 6763, section 9).
const SERVICE_TYPES: &str = "_services._dns-sd._udp.local.";

/// What a record tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    /// An IPv4 address.
    A(Ipv4Addr),
    /// An IPv6 address.
    Aaaa(Ipv6Addr),
    /// A name, e.g. the instance of a service type.
    Ptr(String),
    /// Priority, weight, port and host of a service.
    Srv(u16, u16, u16, String),
    /// Keys and values, each with a length byte.
    Txt(Vec<u8>),
    /// The only record type its name has.
    Nsec(u16),
}

impl Data {
    pub(crate) fn kind(&self) -> u16 {
        match self {
            Self::A(_) => A,
            Self::Aaaa(_) => AAAA,
            Self::Ptr(_) => PTR,
            Self::Srv(..) => SRV,
            Self::Txt(_) => TXT,
            Self::Nsec(_) => NSEC,
        }
    }
}

/// A record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// Its name, with the final dot.
    pub name: String,
    /// No other host has records of this name and type; others forget what they kept.
    pub unique: bool,
    /// Seconds other hosts keep it; 0 withdraws it.
    pub ttl: u32,
    /// What it tells.
    pub data: Data,
}

/// Names count without regard to case.
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Record {
    /// Whether both tell the same, whatever time they are kept.
    pub(crate) fn same(&self, other: &Self) -> bool {
        let data = match (&self.data, &other.data) {
            (Data::Ptr(a), Data::Ptr(b)) => same_name(a, b),
            (Data::Srv(p, w, port, a), Data::Srv(q, v, other, b)) => {
                (p, w, port) == (q, v, other) && same_name(a, b)
            }
            (a, b) => a == b,
        };
        data && same_name(&self.name, &other.name)
    }
}

/// The service of this server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    /// The service type, e.g. `_akkudoktor-eos._tcp.local.`.
    pub kind: String,
    /// The instance name without the type.
    pub instance: String,
    /// The host name of the addresses, `….local.`.
    pub server: String,
    /// The port of the server.
    pub port: u16,
    /// Keys and values for clients.
    pub properties: Vec<(String, String)>,
    /// The addresses of the server.
    pub addresses: Vec<IpAddr>,
}

impl Service {
    /// The full name: instance and type.
    #[must_use]
    pub fn name(&self) -> String {
        format!("{}.{}", self.instance, self.kind)
    }

    fn unique(&self, name: String, ttl: u32, data: Data) -> Record {
        Record {
            name,
            unique: true,
            ttl,
            data,
        }
    }

    pub(crate) fn pointer(&self) -> Record {
        Record {
            name: self.kind.clone(),
            unique: false,
            ttl: OTHER_TTL,
            data: Data::Ptr(self.name()),
        }
    }

    pub(crate) fn service(&self) -> Record {
        let data = Data::Srv(0, 0, self.port, self.server.clone());
        self.unique(self.name(), HOST_TTL, data)
    }

    pub(crate) fn text(&self) -> Record {
        let mut data = Vec::new();
        for (key, value) in &self.properties {
            let item = format!("{key}={value}");
            // Longer ones do not occur: versions, ports and identifiers.
            let item = &item.as_bytes()[..item.len().min(255)];
            data.push(u8::try_from(item.len()).unwrap_or(u8::MAX));
            data.extend(item);
        }
        self.unique(self.name(), OTHER_TTL, Data::Txt(data))
    }

    /// The addresses, those of IPv4 first.
    pub(crate) fn hosts(&self) -> Vec<Record> {
        let v4 = self.addresses.iter().filter_map(|address| match address {
            IpAddr::V4(address) => Some(Data::A(*address)),
            IpAddr::V6(_) => None,
        });
        let v6 = self.addresses.iter().filter_map(|address| match address {
            IpAddr::V6(address) => Some(Data::Aaaa(*address)),
            IpAddr::V4(_) => None,
        });
        v4.chain(v6)
            .map(|data| self.unique(self.server.clone(), HOST_TTL, data))
            .collect()
    }

    /// With addresses of one IP version only: that there are none of the other.
    pub(crate) fn no_others(&self) -> Option<Record> {
        let v4 = self.addresses.iter().any(IpAddr::is_ipv4);
        let v6 = self.addresses.iter().any(IpAddr::is_ipv6);
        (v4 != v6).then(|| {
            let data = Data::Nsec(if v4 { A } else { AAAA });
            self.unique(self.server.clone(), HOST_TTL, data)
        })
    }

    /// The addresses and what is known about others.
    pub(crate) fn hosts_and_no_others(&self) -> Vec<Record> {
        let mut records = self.hosts();
        records.extend(self.no_others());
        records
    }

    /// The records of an announcement.
    pub(crate) fn records(&self) -> Vec<Record> {
        let mut records = vec![self.pointer(), self.service(), self.text()];
        records.extend(self.hosts_and_no_others());
        records
    }

    /// The answers to a question for `name` and `kind` (`QueryHandler._answer_question`), `None`
    /// for a question that is not about this service. `known` suppresses an answer.
    pub(crate) fn answers(
        &self,
        name: &str,
        kind: u16,
        known: impl Fn(&Record) -> bool,
    ) -> Option<Vec<Answer>> {
        let mut answers = Vec::new();
        let mut asked = false;
        if kind == PTR && same_name(name, SERVICE_TYPES) {
            asked = true;
            answers.push((
                Record {
                    name: SERVICE_TYPES.to_owned(),
                    data: Data::Ptr(self.kind.clone()),
                    ..self.pointer()
                },
                vec![],
            ));
        } else {
            if matches!(kind, PTR | ANY) && same_name(name, &self.kind) {
                asked = true;
                let mut more = vec![self.service(), self.text()];
                more.extend(self.hosts_and_no_others());
                answers.push((self.pointer(), more));
            }
            if matches!(kind, A | AAAA | ANY) && same_name(name, &self.server) {
                asked = true;
                answers.extend(self.host_answers(kind, &known));
            }
            if matches!(kind, SRV | ANY) && same_name(name, &self.name()) {
                asked = true;
                answers.push((self.service(), self.hosts_and_no_others()));
            }
            if matches!(kind, TXT | ANY) && same_name(name, &self.name()) {
                asked = true;
                answers.push((self.text(), vec![]));
            }
        }
        answers.retain(|(record, _)| !known(record));
        asked.then_some(answers)
    }

    /// `_add_address_answers`. The addresses of the other IP version come along. zeroconf
    /// gives a question for all records of the host no answer: no address is of type ANY.
    fn host_answers(&self, kind: u16, known: &impl Fn(&Record) -> bool) -> Vec<Answer> {
        let (asked, mut others): (Vec<_>, Vec<_>) = self
            .hosts()
            .into_iter()
            .partition(|record| record.data.kind() == kind);
        if asked.is_empty() {
            let none = self.no_others().filter(|_| kind != ANY);
            return none.map(|record| (record, vec![])).into_iter().collect();
        }
        others.extend(self.no_others());
        let asked = asked.into_iter().filter(|record| !known(record));
        asked.map(|record| (record, others.clone())).collect()
    }
}
