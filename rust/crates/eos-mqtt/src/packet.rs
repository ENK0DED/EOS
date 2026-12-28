//! The packets of MQTT 3.1.1 (and 3.1, which paho falls back to) the client sends and reads.

use crate::{Message, Options, PublishError};

/// Seconds without traffic after which the client pings the broker.
pub const KEEP_ALIVE_S: u16 = 60;

/// The longest packet accepted from a broker. A client without subscriptions gets only
/// packets of two bytes after their header.
const MAX_INCOMING: usize = 1024;

/// The longest payload (`publish` of paho), and the largest number a remaining length holds.
const MAX_LENGTH: usize = 268_435_455;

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

/// A text with its length in two bytes; an error with `message` if it is longer than that.
fn push_text(packet: &mut Vec<u8>, text: &str, message: &'static str) -> Result<(), PublishError> {
    let length = u16::try_from(text.len()).map_err(|_| PublishError(message))?;
    packet.extend(length.to_be_bytes());
    packet.extend(text.as_bytes());
    Ok(())
}

fn with_header(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(body.len() + 5);
    packet.push(kind);
    push_length(&mut packet, body.len());
    packet.extend(body);
    packet
}

/// `CONNECT` with a clean session and the last will (`_send_connect` of paho).
///
/// # Errors
///
/// A text of more than 65,535 bytes. The thread of paho ends unnoticed there
/// (`struct.error`), before it sent anything.
pub fn connect(
    options: &Options,
    protocol: Protocol,
    client_id: &str,
) -> Result<Vec<u8>, PublishError> {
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
    push_text(&mut body, name, "Protocol name is too long.")?;
    body.extend([version, flags]);
    body.extend(KEEP_ALIVE_S.to_be_bytes());
    push_text(&mut body, client_id, "Client identifier is too long.")?;
    push_text(&mut body, &options.farewell.topic, TOPIC_TOO_LONG)?;
    push_text(
        &mut body,
        &options.farewell.payload,
        "Last will is too long.",
    )?;
    if let Some((user, password)) = &options.login {
        push_text(&mut body, user, "MQTT user name is too long.")?;
        if let Some(password) = password {
            push_text(&mut body, password, "MQTT password is too long.")?;
        }
    }
    Ok(with_header(0x10, &body))
}

const TOPIC_TOO_LONG: &str = "Publish topic is too long.";

/// `PUBLISH` with QoS 1, retained, after the checks of `Client.publish` of paho.
///
/// # Errors
///
/// No topic, a wildcard in it, a topic, payload or packet that is too long.
pub fn publish(message: &Message, id: u16) -> Result<Vec<u8>, PublishError> {
    if message.topic.is_empty() {
        return Err(PublishError("Invalid topic."));
    }
    if message.topic.contains(['+', '#']) {
        return Err(PublishError("Publish topic cannot contain wildcards."));
    }
    let length = publish_length(message.topic.len(), message.payload.len())?;
    let mut body = Vec::with_capacity(length);
    push_text(&mut body, &message.topic, TOPIC_TOO_LONG)?;
    body.extend(id.to_be_bytes());
    body.extend(message.payload.as_bytes());
    Ok(with_header(0x33, &body))
}

/// The remaining length of a `PUBLISH`: the topic with its length, the identifier and the
/// payload.
fn publish_length(topic: usize, payload: usize) -> Result<usize, PublishError> {
    if topic > usize::from(u16::MAX) {
        return Err(PublishError(TOPIC_TOO_LONG));
    }
    if payload > MAX_LENGTH {
        return Err(PublishError("Payload too large."));
    }
    let length = 2 + topic + 2 + payload;
    if length > MAX_LENGTH {
        return Err(PublishError("Packet too large"));
    }
    Ok(length)
}

/// Mark a `PUBLISH` as sent before.
pub fn repeat(publish: &mut [u8]) {
    if let Some(kind) = publish.first_mut() {
        *kind |= 0x08;
    }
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
    /// A packet the client has no use for. paho answers some of them; a broker sends none
    /// to a client that only publishes with QoS 1.
    Other,
}

/// A packet paho ends the connection for ("Protocol error"), or a longer one than a client
/// without subscriptions can get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed;

/// The granted QoS and reason codes `ReasonCode` of paho knows for `SUBACK`.
const SUBSCRIBED: [u8; 12] = [
    0, 1, 2, 0x80, 0x83, 0x87, 0x8F, 0x91, 0x97, 0x9E, 0xA1, 0xA2,
];

/// Whether paho can read a `PUBLISH` with these flags and body.
fn is_publish(flags: u8, body: &[u8]) -> bool {
    let Some((length, rest)) = body.split_first_chunk() else {
        return false;
    };
    let topic = usize::from(u16::from_be_bytes(*length));
    let number = match flags >> 1 & 3 {
        0 => 0,
        3 => return false,
        _ => 2,
    };
    topic > 0 && rest.len() >= topic + number
}

/// Take the first complete packet out of `buffer`; `None` while it is incomplete. What is
/// an error is one for paho (`_packet_handle`): it does not look at reserved flags and
/// ignores a confirmation of an unknown message.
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
        // `PUBACK`, and `PUBCOMP`, which paho treats alike.
        (4 | 7, [high, low]) => Incoming::PubAck(u16::from_be_bytes([*high, *low])),
        (13, []) => Incoming::PingResp,
        // `PUBREC`, `PUBREL`, `UNSUBACK`, `PINGREQ`.
        (5 | 6 | 11, [_, _]) | (12, []) => Incoming::Other,
        (3, body) if is_publish(kind, body) => Incoming::Other,
        // `SUBACK`
        (9, [_, _, codes @ ..]) if codes.iter().all(|code| SUBSCRIBED.contains(code)) => {
            Incoming::Other
        }
        // Also `DISCONNECT`, which a broker sends only with MQTT 5.
        _ => return Err(Malformed),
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
    use super::{Incoming, MAX_LENGTH, Malformed, PublishError, publish_length, take};

    #[test]
    fn a_message_fits_into_the_length_of_its_packet() {
        // Texts of paho 2.2.0: `Client.publish` and `_pack_remaining_length`.
        for (topic, payload, length) in [
            (3, MAX_LENGTH - 7, Ok(MAX_LENGTH)),
            (3, MAX_LENGTH - 6, Err(PublishError("Packet too large"))),
            (3, MAX_LENGTH, Err(PublishError("Packet too large"))),
            (3, MAX_LENGTH + 1, Err(PublishError("Payload too large."))),
            (65_535, 0, Ok(65_539)),
            (65_536, 0, Err(PublishError("Publish topic is too long."))),
        ] {
            assert_eq!(publish_length(topic, payload), length, "{topic} {payload}");
        }
    }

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
        ] {
            assert_eq!(take(&mut bytes.to_vec()), Err(Malformed), "{bytes:?}");
        }
        // A packet of type 4 with 84 bytes: no confirmation before the rest is there.
        assert_eq!(take(&mut b"HTTP/1.1 400 Bad Request".to_vec()), Ok(None));
    }
}
