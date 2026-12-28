//! Replays the golden cases of `server/server.py` and of what its validators call
//! (`ipaddress.ip_address`, `urllib.parse.urlsplit`, the codec idna)
//! (`parity/targets/commonsettings.py`).

mod common;

use common::{Raised, in_context, str_arg};
use eos_commonsettings::ipaddress::{Address, ip_address};
use eos_commonsettings::runtime::{HostLookup, SystemHostLookup};
use eos_commonsettings::urlparse::{NFKC_DELIMITER_CHARACTERS, urlsplit};
use eos_commonsettings::{runtime, server};
use eos_parity::{Case, Error, Report, Value as Golden};

#[test]
fn server_validate() -> Result<(), Error> {
    common::replay_validate("commonsettings/server/validate")
}

#[test]
fn server_assign() -> Result<(), Error> {
    common::replay_assign("commonsettings/server/assign")
}

/// `Raised` of a Python exception.
fn raised(class: &str, message: String) -> Raised {
    Raised {
        class: class.to_owned(),
        message,
    }
}

#[test]
fn validate_ip_or_hostname() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/server/validate_ip_or_hostname_observed")?.calls {
        let value = str_arg(call, "value")?;
        let (result, observed) = in_context(call, || server::validate_ip_or_hostname(value));
        let mut pairs = vec![match result {
            Ok(value) => ("ok", Golden::Str(value)),
            Err(error) => (
                "raised",
                Golden::List(vec![Golden::Str(error.class), Golden::Str(error.message)]),
            ),
        }];
        observed.add_to(&mut pairs);
        report.add(call.compare_outcome(Ok::<_, Raised>(Golden::map(pairs))));
    }
    report.finish();
    Ok(())
}

/// `socket.gethostbyname` of the machine for names that need no resolver, against
/// `SystemHostLookup`; and the names beyond ASCII, recorded with CPython's codec idna,
/// which are not replayed.
#[test]
fn system_gethostbyname() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/server/system_gethostbyname")?.calls {
        let outcome = match SystemHostLookup.gethostbyname(str_arg(call, "name")?) {
            Ok(address) => ("ok", Golden::Str(address)),
            Err(error) => ("raised", common::raised_entry(&error)),
        };
        report.add(call.compare_result(Golden::map([outcome])));
    }
    // WAITING (idna): nameprep over the Unicode 3.2.0 database and punycode are not ported;
    // `SystemHostLookup` refuses these names with the typed error `Unported`.
    for call in &Case::load("commonsettings/server/validate_ip_or_hostname_observed_idna")?.calls {
        let name = str_arg(call, "value")?;
        let refused = SystemHostLookup.gethostbyname(name);
        assert!(
            matches!(&refused, Err(error) if error.class == "Unported"),
            "{name:?}: {refused:?}"
        );
        call.skip("the codec idna for names beyond ASCII is not ported");
    }
    for call in &Case::load("commonsettings/server/validate_idna")?.calls {
        call.skip("the codec idna for names beyond ASCII is not ported");
    }
    report.finish();
    Ok(())
}

#[test]
fn ip_address_version() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/server/ip_address_version")?.calls {
        let outcome = match ip_address(str_arg(call, "text")?) {
            Ok(Address::V4(_)) => Ok(Golden::from(4_i64)),
            Ok(Address::V6(..)) => Ok(Golden::from(6_i64)),
            Err(message) => Err(raised("ValueError", message)),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// A str or `None`.
fn optional(text: Option<&str>) -> Golden {
    text.map_or(Golden::Null, |text| Golden::Str(text.to_owned()))
}

#[test]
fn urlsplit_parts() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/server/urlsplit_parts")?.calls {
        let outcome = urlsplit(str_arg(call, "url")?)
            .map(|parts| {
                let port = match parts.port() {
                    Ok(port) => Golden::map([(
                        "ok",
                        port.map_or(Golden::Null, |port| Golden::from(i64::from(port))),
                    )]),
                    Err(message) => Golden::map([(
                        "raised",
                        Golden::List(vec![
                            Golden::Str("ValueError".to_owned()),
                            Golden::Str(message),
                        ]),
                    )]),
                };
                Golden::map([
                    ("scheme", Golden::Str(parts.scheme.clone())),
                    ("netloc", Golden::Str(parts.netloc.clone())),
                    ("path", Golden::Str(parts.path.clone())),
                    ("query", Golden::Str(parts.query.clone())),
                    ("fragment", Golden::Str(parts.fragment.clone())),
                    ("username", optional(parts.username())),
                    ("password", optional(parts.password())),
                    ("hostname", optional(parts.hostname().as_deref())),
                    ("port", port),
                ])
            })
            .map_err(|message| raised("ValueError", message));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn idna_encode_ascii() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/server/idna_encode_ascii")?.calls {
        let name = str_arg(call, "name")?;
        let outcome = runtime::idna_encode_ascii(name)
            .map(|()| Golden::Str(name.to_owned()))
            .map_err(|error| raised(&error.class, error.message));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn netloc_nfkc_delimiters() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/server/netloc_nfkc_delimiters")?.calls {
        let codes = NFKC_DELIMITER_CHARACTERS
            .iter()
            .map(|&c| Golden::from(i64::from(u32::from(c))))
            .collect();
        report.add(call.compare_outcome(Ok::<_, Raised>(Golden::List(codes))));
    }
    report.finish();
    Ok(())
}

#[test]
fn hostname_characters() -> Result<(), Error> {
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for c in (0..=0x10_FFFF_u32).filter_map(char::from_u32) {
        if !server::is_hostname_character(c) {
            continue;
        }
        let code = u32::from(c);
        match ranges.last_mut() {
            Some((_, last)) if *last + 1 == code => *last = code,
            _ => ranges.push((code, code)),
        }
    }
    let table = Golden::List(
        ranges
            .into_iter()
            .map(|(first, last)| {
                Golden::List(vec![
                    Golden::from(i64::from(first)),
                    Golden::from(i64::from(last)),
                ])
            })
            .collect(),
    );
    let mut report = Report::new();
    for call in &Case::load("commonsettings/server/hostname_characters")?.calls {
        report.add(call.compare_outcome(Ok::<_, Raised>(table.clone())));
    }
    report.finish();
    Ok(())
}

#[test]
fn server_defaults() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/server/server_defaults")?.calls {
        report.add(call.compare_outcome(Ok::<_, Raised>(Golden::List(vec![
            Golden::Str(server::get_default_host().to_owned()),
            Golden::from(server::get_default_port()),
        ]))));
    }
    report.finish();
    Ok(())
}
