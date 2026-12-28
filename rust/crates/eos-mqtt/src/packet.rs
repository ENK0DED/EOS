//! The packets of MQTT 3.1.1 (and 3.1, which paho falls back to) the client sends and reads.

use crate::{Message, Options, PublishError};

/// Seconds without traffic after which the client pings the broker.
pub const KEEP_ALIVE_S: u16 = 60;

/// The longest packet accepted from a broker. A client without subscriptions gets only
/// packets of two bytes after their header.
const MAX_INCOMING: usize = 1024;

/// The longest payload (`publish` of paho).
const MAX_PAYLOAD: usize = 268_435_455;

/// `PINGREQ`.
pub const PINGREQ: [u8; 2] = [0xC0, 0];

/// `DISCONNECT`.
pub const DISCONNECT: [u8; 2] = [0xE0, 0];

/// The protocol of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// MQTT 3.1, for a broker that refuses 3.1.1.
    V31,
    /// MQTT 3.1.1.
    V311,
}

/// A remaining length: seven bits per byte, the lowest first.
fn push_length(packet: &mut Vec<u8>, mut length: usize) {
    loop {
        let byte = (length % 128) as u8;
        length /= 128;
        packet.push(if length > 0 { byte | 0x80 } else { byte });
        if length == 0 {
            return;
        }
    }
}

/// A text or bytes with its length in two bytes.
fn push_text(packet: &mut Vec<u8>, text: &str) {
    let length = u16::try_from(text.len()).unwrap_or(u16::MAX);
    packet.extend(length.to_be_bytes());
    packet.extend(&text.as_bytes()[..usize::from(length)]);
}

fn with_header(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(body.len() + 5);
    packet.push(kind);
    push_length(&mut packet, body.len());
    packet.extend(body);
    packet
}

/// `CONNECT` with a clean session and the last will (`_send_connect` of paho).
#[must_use]
pub fn connect(options: &Options, protocol: Protocol, client_id: &str) -> Vec<u8> {
    let (name, version) = match protocol {
        Protocol::V31 => ("MQIsdp", 3),
        Protocol::V311 => ("MQTT", 4),
    };
    // Clean session, last will, QoS 1 of the will, retained will.
    let mut flags = 0x02 | 0x04 | 0x08 | 0x20;
    if let Some((_, password)) = &options.login {
        flags |= 0x80;
        if password.is_some() {
            flags |= 0x40;
        }
    }
    let mut body = Vec::new();
    push_text(&mut body, name);
    body.extend([version, flags]);
    body.extend(KEEP_ALIVE_S.to_be_bytes());
    push_text(&mut body, client_id);
    push_text(&mut body, &options.farewell.topic);
    push_text(&mut body, &options.farewell.payload);
    if let Some((user, password)) = &options.login {
        push_text(&mut body, user);
        if let Some(password) = password {
            push_text(&mut body, password);
        }
    }
    with_header(0x10, &body)
}

/// `PUBLISH` with QoS 1, retained; `again` marks a repeated one.
#[must_use]
pub fn publish(message: &Message, id: u16, again: bool) -> Vec<u8> {
    let mut body = Vec::with_capacity(message.topic.len() + message.payload.len() + 4);
    push_text(&mut body, &message.topic);
    body.extend(id.to_be_bytes());
    body.extend(message.payload.as_bytes());
    with_header(if again { 0x3B } else { 0x33 }, &body)
}

/// The checks of `Client.publish` of paho.
///
/// # Errors
///
/// A wildcard in the topic, a topic or payload that is too long.
pub fn check(message: &Message) -> Result<(), PublishError> {
    if message.topic.contains(['+', '#']) {
        return Err(PublishError("Publish topic cannot contain wildcards."));
    }
    if message.topic.len() > usize::from(u16::MAX) {
        return Err(PublishError("Publish topic is too long."));
    }
    if message.payload.len() > MAX_PAYLOAD {
        return Err(PublishError("Payload too large."));
    }
    Ok(())
}

/// A packet from the broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Incoming {
    /// The answer to `CONNECT` with its return code.
    ConnAck(u8),
    /// The confirmation of a message.
    PubAck(u16),
    /// The answer to a ping.
    PingResp,
    /// A packet the client has no use for.
    Other,
}

/// The broker does not speak MQTT, or sent a longer packet than a client without
/// subscriptions can get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed;

/// Take the first complete packet out of `buffer`; `None` while it is incomplete.
///
/// # Errors
///
/// [`Malformed`].
pub fn take(buffer: &mut Vec<u8>) -> Result<Option<Incoming>, Malformed> {
    let Some(&kind) = buffer.first() else {
        return Ok(None);
    };
    let (mut length, mut header) = (0_usize, 1);
    loop {
        let Some(&byte) = buffer.get(header) else {
            return Ok(None);
        };
        length |= usize::from(byte & 0x7F) << (7 * (header - 1));
        header += 1;
        if byte & 0x80 == 0 {
            break;
        }
        if header > 4 {
            return Err(Malformed);
        }
    }
    if length > MAX_INCOMING {
        return Err(Malformed);
    }
    let Some(body) = buffer.get(header..header + length) else {
        return Ok(None);
    };
    let packet = match (kind >> 4, body) {
        (2, [_, code]) => Incoming::ConnAck(*code),
        (4, [high, low]) => Incoming::PubAck(u16::from_be_bytes([*high, *low])),
        (13, []) => Incoming::PingResp,
        (2 | 4 | 13, _) => return Err(Malformed),
        _ => Incoming::Other,
    };
    buffer.drain(..header + length);
    Ok(Some(packet))
}

/// The reason of a refused login (`convert_connack_rc_to_reason_code` of paho).
#[must_use]
pub fn refusal(code: u8) -> &'static str {
    match code {
        1 => "Unsupported protocol version",
        2 => "Client identifier not valid",
        3 => "Server unavailable",
        4 => "Bad user name or password",
        5 => "Not authorized",
        _ => "Unspecified error",
    }
}

#[cfg(test)]
mod tests {
    use super::{Incoming, Malformed, take};

    #[test]
    fn packets_are_taken_one_by_one_and_bounded() {
        let mut buffer = vec![0x20, 2, 0, 5, 0x40, 2, 1, 2, 0xD0];
        assert_eq!(take(&mut buffer), Ok(Some(Incoming::ConnAck(5))));
        assert_eq!(take(&mut buffer), Ok(Some(Incoming::PubAck(258))));
        assert_eq!(take(&mut buffer), Ok(None));
        buffer.push(0);
        assert_eq!(take(&mut buffer), Ok(Some(Incoming::PingResp)));
        assert_eq!(take(&mut buffer), Ok(None));
        for bytes in [
            &[0x30, 0xFF, 0xFF, 0xFF, 0xFF, 1][..],
            &[0x30, 0x81, 0x08],
            &[0x40, 1, 0],
            b"HTTP/1.1 400 Bad Request",
        ] {
            let mut buffer = bytes.to_vec();
            let answer = take(&mut buffer);
            // "HT..." is a packet of type 4 with 84 bytes: neither a confirmation.
            assert!(matches!(answer, Err(Malformed) | Ok(None)), "{bytes:?}");
        }
    }
}
