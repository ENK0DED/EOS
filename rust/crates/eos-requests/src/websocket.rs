//! A small WebSocket client (RFC 6455) for the commands of Home Assistant that have no REST
//! counterpart. The reference has none: this is no port.
//!
//! One thread sends text messages and waits for text messages. Every wait ends at the
//! deadline of the connection, however slowly the server sends. No extension, no
//! subprotocol, no binary messages. The connections use the TLS settings of the HTTP
//! requests. The errors name neither the address nor anything the server sent.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::digest;
use ring::rand::{SecureRandom, SystemRandom};
use rustls::{ClientConfig, ClientConnection, StreamOwned};

use crate::error::{Class, Error, Result};
use crate::tls;
use crate::url::urlsplit;
use crate::wire::{self, MAXLINE};

/// The most bytes of one message, over all its frames.
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

/// The most lines of the answer to the upgrade request.
const MAX_HEAD_LINES: usize = 100;

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

fn failed(reason: &str) -> Error {
    Error::new(Class::ConnectionError, format!("WebSocket: {reason}"))
}

fn io_failed(error: &io::Error) -> Error {
    failed(match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "no answer in time",
        _ => "the connection failed",
    })
}

/// `Sec-WebSocket-Accept` for `Sec-WebSocket-Key`. Public for the servers of tests.
#[doc(hidden)]
#[must_use]
pub fn accept_key(key: &str) -> String {
    let text = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    // SHA-1 proves that the server speaks the protocol. It protects nothing.
    STANDARD.encode(digest::digest(
        &digest::SHA1_FOR_LEGACY_USE_ONLY,
        text.as_bytes(),
    ))
}

/// The TCP connection: no receive and no send waits beyond the deadline.
struct Socket {
    tcp: TcpStream,
    deadline: Instant,
}

impl Socket {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(left))
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(self.left()?)?;
        self.tcp.read(buf)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(self.left()?)?;
        self.tcp.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

trait Connection: Read + Write + Send {}
impl<T: Read + Write + Send> Connection for T {}

/// An open connection.
pub struct WebSocket {
    connection: BufReader<Box<dyn Connection>>,
    random: SystemRandom,
}

impl std::fmt::Debug for WebSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebSocket")
    }
}

impl WebSocket {
    /// Connect to `url` (`ws://` or `wss://`) and upgrade. A redirect is a failure.
    pub(crate) fn connect(
        url: &str,
        tls_config: Option<&Arc<ClientConfig>>,
        deadline: Instant,
    ) -> Result<Self> {
        let invalid = || failed("invalid address");
        let split = urlsplit(url).map_err(|_| invalid())?;
        let secure = match split.scheme.as_str() {
            "ws" => false,
            "wss" => true,
            _ => return Err(invalid()),
        };
        let host = split.hostname().ok_or_else(invalid)?;
        let given_port = split.port().map_err(|_| invalid())?;
        let port = given_port.unwrap_or(if secure { 443 } else { 80 });
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io_failed(&io::ErrorKind::TimedOut.into()));
        }
        let tcp =
            wire::connect(&host, port, Some(left)).map_err(|_| failed("the connection failed"))?;
        let socket = Socket { tcp, deadline };
        let connection: Box<dyn Connection> = if secure {
            let config = match tls_config {
                Some(config) => Arc::clone(config),
                None => tls::default_config().map_err(|_| failed("TLS is not available"))?,
            };
            let session = tls::session(config, &host).map_err(|_| invalid())?;
            Box::new(StreamOwned::<ClientConnection, Socket>::new(
                session, socket,
            ))
        } else {
            Box::new(socket)
        };
        let mut socket = Self {
            connection: BufReader::new(connection),
            random: SystemRandom::new(),
        };
        let authority = given_port.map_or(host.clone(), |port| format!("{host}:{port}"));
        let path = if split.path.is_empty() {
            "/"
        } else {
            &split.path
        };
        if [authority.as_str(), path]
            .iter()
            .any(|part| part.bytes().any(|b| b <= b' ' || b >= 0x7f))
        {
            return Err(invalid());
        }
        socket.upgrade(&authority, path)?;
        Ok(socket)
    }

    fn upgrade(&mut self, authority: &str, path: &str) -> Result<()> {
        let key = STANDARD.encode(self.random_bytes::<16>()?);
        self.write(
            format!(
                "GET {path} HTTP/1.1\r\nHost: {authority}\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n\
                 Sec-WebSocket-Version: 13\r\n\r\n"
            )
            .as_bytes(),
        )?;
        let refused = || failed("the server did not upgrade the connection");
        let status = self.head_line()?;
        if !status.starts_with("HTTP/1.1 101") {
            return Err(refused());
        }
        let (mut upgraded, mut accepted) = (false, false);
        for _ in 0..MAX_HEAD_LINES {
            let line = self.head_line()?;
            if line.is_empty() {
                return if upgraded && accepted {
                    Ok(())
                } else {
                    Err(refused())
                };
            }
            let (name, value) = line.split_once(':').ok_or_else(refused)?;
            let value = value.trim();
            if name.eq_ignore_ascii_case("upgrade") {
                upgraded = value.eq_ignore_ascii_case("websocket");
            } else if name.eq_ignore_ascii_case("sec-websocket-accept") {
                accepted = value == accept_key(&key);
            }
        }
        Err(refused())
    }

    fn head_line(&mut self) -> Result<String> {
        let mut line = Vec::new();
        self.connection
            .by_ref()
            .take(MAXLINE as u64)
            .read_until(b'\n', &mut line)
            .map_err(|error| io_failed(&error))?;
        let line = line
            .strip_suffix(b"\r\n")
            .ok_or_else(|| failed("invalid answer to the upgrade"))?;
        Ok(String::from_utf8_lossy(line).into_owned())
    }

    fn random_bytes<const N: usize>(&self) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        self.random
            .fill(&mut bytes)
            .map_err(|_| failed("no random bytes"))?;
        Ok(bytes)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let connection = self.connection.get_mut();
        connection
            .write_all(bytes)
            .and_then(|()| connection.flush())
            .map_err(|error| io_failed(&error))
    }

    /// One whole message in one frame, masked as every frame of a client.
    fn write_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<()> {
        let mask: [u8; 4] = self.random_bytes()?;
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | opcode);
        match payload.len() {
            length @ 0..=125 => frame.push(0x80 | length as u8),
            length @ 126..=0xffff => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(length as u16).to_be_bytes());
            }
            length => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(length as u64).to_be_bytes());
            }
        }
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
        self.write(&frame)
    }

    fn read_bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        self.connection
            .read_exact(&mut bytes)
            .map_err(|error| io_failed(&error))?;
        Ok(bytes)
    }

    /// Append one frame of at most `limit` bytes to `payload`: its opcode, and whether it is
    /// the last one of its message.
    fn read_frame(&mut self, payload: &mut Vec<u8>, limit: usize) -> Result<(u8, bool)> {
        let [first, second] = self.read_bytes()?;
        let (last, opcode) = (first & 0x80 != 0, first & 0x0f);
        let control = opcode >= CLOSE;
        // Reserved bits belong to extensions, only clients mask.
        if first & 0x70 != 0 || second & 0x80 != 0 || control && (!last || second > 125) {
            return Err(failed("invalid frame"));
        }
        let length = match second {
            126 => u64::from(u16::from_be_bytes(self.read_bytes()?)),
            127 => u64::from_be_bytes(self.read_bytes()?),
            length => u64::from(length),
        };
        if !control && length > limit as u64 {
            return Err(failed("the message is too large"));
        }
        // Grows with what arrives, not with what the frame announces.
        let read = self
            .connection
            .by_ref()
            .take(length)
            .read_to_end(payload)
            .map_err(|error| io_failed(&error))?;
        if (read as u64) < length {
            return Err(failed("the connection failed"));
        }
        Ok((opcode, last))
    }

    /// Send a text message.
    ///
    /// # Errors
    ///
    /// `ConnectionError` if the connection fails or the deadline has passed.
    pub fn send(&mut self, text: &str) -> Result<()> {
        self.write_frame(TEXT, text.as_bytes())
    }

    /// Wait for the next text message. Pings before it are answered.
    ///
    /// # Errors
    ///
    /// `ConnectionError` if the connection fails or ends, at the deadline, and for a message
    /// that is no text or has more than [`MAX_MESSAGE_BYTES`].
    pub fn receive(&mut self) -> Result<String> {
        let mut message = Vec::new();
        let mut started = false;
        loop {
            let begin = message.len();
            let (opcode, last) = self.read_frame(&mut message, MAX_MESSAGE_BYTES - begin)?;
            match opcode {
                PING => {
                    let payload = message.split_off(begin);
                    self.write_frame(PONG, &payload)?;
                }
                PONG => message.truncate(begin),
                CLOSE => return Err(failed("the server closed the connection")),
                TEXT if !started => started = true,
                CONTINUATION if started => {}
                _ => return Err(failed("unexpected frame")),
            }
            if last && opcode < CLOSE {
                return String::from_utf8(message).map_err(|_| failed("the message is no text"));
            }
        }
    }

    /// Tell the server that this was all, and do not wait for its answer.
    pub fn close(mut self) {
        let _ = self.write_frame(CLOSE, &1000_u16.to_be_bytes());
    }
}
