//! `server/containerhealthcheck.py`: the container probe and the publication of the
//! port it probes.
//!
//! The probe reads the port from the file named by `EOS_HEALTHCHECK_PORT_FILE` and asks
//! `GET http://127.0.0.1:<port>/v1/health` without a proxy, as urllib does (3 s timeout).
//! Its error texts are those of Python: `KeyError`, `OSError` (`[Errno n] text: 'path'`),
//! `int()` (`invalid literal ...`, the digit limit), `UnicodeDecodeError`, `URLError`,
//! `HTTPError`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use eos_time::pystr;
use num_bigint::BigInt;

use crate::cli::py_int;

/// `PORT_FILE_ENV`.
pub const PORT_FILE_ENV: &str = "EOS_HEALTHCHECK_PORT_FILE";

/// The timeout of the probe.
const TIMEOUT: Duration = Duration::from_secs(3);

/// `str(OSError)` of an I/O error: `[Errno n] text`, with `: 'path'` when it has one.
fn os_error(error: &std::io::Error, path: Option<&Path>) -> String {
    let Some(code) = error.raw_os_error() else {
        return error.to_string();
    };
    let shown = error.to_string();
    let text = shown
        .strip_suffix(&format!(" (os error {code})"))
        .unwrap_or(&shown)
        .to_owned();
    match path {
        Some(path) => format!(
            "[Errno {code}] {text}: {}",
            pystr::repr(&path.to_string_lossy())
        ),
        None => format!("[Errno {code}] {text}"),
    }
}

/// `int(text)` with the `ValueError` text of CPython.
fn int_of(text: &str) -> Result<BigInt, String> {
    if let Some(number) = py_int(text) {
        return Ok(number);
    }
    // `py_int` refuses more than 4300 digits; CPython names the count.
    let body = text.trim().trim_start_matches(['+', '-']);
    let digits = body.chars().filter(|c| *c != '_').count();
    if digits > 4300
        && body
            .chars()
            .all(|c| c == '_' || pystr::decimal_value(c).is_some())
    {
        let unlimited: String = body
            .chars()
            .filter(|c| *c != '_')
            .take(4300)
            .collect::<String>();
        if py_int(&unlimited).is_some() {
            return Err(format!(
                "Exceeds the limit (4300 digits) for integer string conversion: value has \
                 {digits} digits; use sys.set_int_max_str_digits() to increase the limit"
            ));
        }
    }
    // `%.200R`: the repr cut to 200 characters.
    let shown: String = pystr::repr(text).chars().take(200).collect();
    Err(format!("invalid literal for int() with base 10: {shown}"))
}

/// `str(Path(text))`: empty and `.` parts dropped, a trailing slash dropped, `.` for
/// nothing; two leading slashes stay two.
fn pathlib_str(text: &str) -> String {
    let root = if text.starts_with("//") && !text.starts_with("///") {
        "//"
    } else if text.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = text
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let joined = format!("{root}{}", parts.join("/"));
    if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}

/// `Path.read_text(encoding="utf-8")`: universal newlines.
fn read_text(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|error| os_error(&error, Some(path)))?;
    let text = pystr::decode_utf8(&bytes).map_err(|error| error.message)?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// What the probe ends with: the exit status and what it wrote to stderr.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// 0: healthy.
    pub status: i32,
    /// `EOS healthcheck failed: <error>` and a newline, or nothing.
    pub stderr: String,
}

fn failed(message: &str) -> Outcome {
    Outcome {
        status: 1,
        stderr: format!("EOS healthcheck failed: {message}\n"),
    }
}

/// The status and reason of the answer to `GET /v1/health` on the port.
fn get_health(port: u16) -> Result<(u16, String), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let url_error = |error: &std::io::Error| {
        if error.kind() == std::io::ErrorKind::TimedOut {
            "<urlopen error timed out>".to_owned()
        } else {
            format!("<urlopen error {}>", os_error(error, None))
        }
    };
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT).map_err(|e| url_error(&e))?;
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let request = format!(
        "GET /v1/health HTTP/1.1\r\nAccept-Encoding: identity\r\nHost: 127.0.0.1:{port}\r\n\
         User-Agent: Python-urllib/3.13\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| url_error(&e))?;
    let read_error = |error: &std::io::Error| {
        if matches!(
            error.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            "timed out".to_owned()
        } else {
            os_error(error, None)
        }
    };
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let count = stream.read(&mut byte).map_err(|e| read_error(&e))?;
        if count == 0 {
            if line.is_empty() {
                return Err("Remote end closed connection without response".to_owned());
            }
            break;
        }
        line.push(byte[0]);
        if byte[0] == b'\n' || line.len() > 65_536 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&line);
    let mut parts = text.trim_end_matches(['\r', '\n']).splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    let status = parts.next().and_then(|code| code.parse::<u16>().ok());
    let reason = parts.next().unwrap_or_default().trim().to_owned();
    match status {
        Some(status) if version.starts_with("HTTP/") && (100..1000).contains(&status) => {
            Ok((status, reason))
        }
        // `http.client.BadStatusLine`, not an `OSError`: the reference ends with a
        // traceback and status 1.
        _ => Err(format!(
            "BadStatusLine: {}",
            pystr::repr(text.trim_end_matches(['\r', '\n']))
        )),
    }
}

/// `main()` with the value of `EOS_HEALTHCHECK_PORT_FILE`.
#[must_use]
pub fn main(port_file: Option<&str>) -> Outcome {
    let Some(port_file) = port_file else {
        return failed(&pystr::repr(PORT_FILE_ENV));
    };
    let text = match read_text(Path::new(&pathlib_str(port_file))) {
        Ok(text) => text,
        Err(message) => return failed(&message),
    };
    let port = match int_of(&text) {
        Ok(port) => port,
        Err(message) => return failed(&message),
    };
    let Some(port) = u16::try_from(&port).ok().filter(|port| *port >= 1) else {
        return failed(&format!("Invalid server port: {port}"));
    };
    match get_health(port) {
        Ok((200, _)) => Outcome {
            status: 0,
            stderr: String::new(),
        },
        Ok((status, _)) if (200..300).contains(&status) => Outcome {
            status: 1,
            stderr: String::new(),
        },
        // `HTTPErrorProcessor`: any other status raises `HTTPError` (redirects are not
        // followed by the port, see PORTING.md).
        Ok((status, reason)) => failed(&format!("HTTP Error {status}: {reason}")),
        Err(message) => failed(&message),
    }
}

/// A name for the temporary file, as `tempfile` makes them (`tmp` and 8 characters).
fn temporary_name(attempt: u32) -> String {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
        ^ u128::from(std::process::id()) << 64
        ^ u128::from(attempt) << 32;
    let mut state = seed;
    let mut name = String::from("tmp");
    for _ in 0..8 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let index = usize::try_from((state >> 64) % LETTERS.len() as u128).unwrap_or(0);
        name.push(char::from(LETTERS[index]));
    }
    name
}

/// `publish_port(port)` with the value of `EOS_HEALTHCHECK_PORT_FILE`: the port written
/// to a temporary file in the folder of the file, then moved over it.
///
/// # Errors
///
/// The `OSError` of making the folder, writing or moving the file.
pub fn publish_port(port: &BigInt, port_file: Option<&str>) -> std::io::Result<()> {
    let Some(port_file) = port_file.filter(|name| !name.is_empty()) else {
        return Ok(());
    };
    let path = PathBuf::from(port_file);
    let folder = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::create_dir_all(&folder)?;
    let mut attempt = 0;
    let (temporary, mut output) = loop {
        let candidate = folder.join(temporary_name(attempt));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 100 => {
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    };
    let written = output
        .write_all(port.to_string().as_bytes())
        .and_then(|()| output.flush());
    drop(output);
    let result = written.and_then(|()| std::fs::rename(&temporary, &path));
    // `temporary_path.unlink(missing_ok=True)` in `finally`.
    let _ = std::fs::remove_file(&temporary);
    result
}
