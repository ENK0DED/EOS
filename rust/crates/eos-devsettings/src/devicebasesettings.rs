//! `devices/settings/devicebasesettings.py`: the device id every device settings class has.

use std::io::Read;

use eos_pydantic::schema::{Field, ModelBuilder, Type};
use eos_pydantic::value::Value;

use crate::common::{settings_base, str_dict};

/// `string.ascii_letters + string.digits`, the alphabet of [`device_default_id`].
pub const DEVICE_ID_ALPHABET: &str =
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// The length of a drawn device id.
pub const DEVICE_ID_LENGTH: usize = 10;

/// `devicebasesettings.py:device_default_id` with the random source as an argument.
///
/// `secrets.choice(alphabet)` is `alphabet[randbelow(62)]`, and `SystemRandom` draws below
/// 62 by rejection: six random bits (the top bits of one random byte, `getrandbits(6)`)
/// until they are below 62. `random_byte` returns the next random byte.
pub fn device_default_id_from(mut random_byte: impl FnMut() -> u8) -> String {
    let alphabet = DEVICE_ID_ALPHABET.as_bytes();
    (0..DEVICE_ID_LENGTH)
        .map(|_| {
            loop {
                let bits = usize::from(random_byte() >> 2);
                if let Some(&letter) = alphabet.get(bits) {
                    break char::from(letter);
                }
            }
        })
        .collect()
}

/// `devicebasesettings.py:device_default_id`: ten random ASCII letters and digits.
///
/// The bytes come from the random source of the operating system (`/dev/urandom`, as
/// `os.urandom` reads it). Where it cannot be read, Python raises `OSError`; the port
/// takes the bytes from the random keys of the standard library's hash maps instead, so
/// that the default factory, which cannot fail, still returns a random id.
#[must_use]
pub fn device_default_id() -> String {
    let mut buffer = [0u8; 64];
    let mut filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut buffer))
        .is_ok();
    let mut position = 0;
    let mut fallback = 0u64;
    device_default_id_from(|| {
        if position == buffer.len() {
            filled = std::fs::File::open("/dev/urandom")
                .and_then(|mut file| file.read_exact(&mut buffer))
                .is_ok();
            position = 0;
        }
        let byte = if filled {
            buffer[position]
        } else {
            use std::hash::{BuildHasher, Hasher};
            fallback += 1;
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(fallback);
            hasher.finish().to_le_bytes()[0]
        };
        position += 1;
        byte
    })
}

/// `devicebasesettings.py:DevicesBaseSettings` as a base: its configuration and the field
/// `device_id`, for a subclass to append its own fields to.
#[must_use]
pub fn devices_base_settings_builder(name: &str) -> ModelBuilder {
    settings_base(name).field(
        "device_id",
        Type::Str,
        Field::factory("device_default_id", || Value::from(device_default_id())).json_schema_extra(
            str_dict(vec![
                ("description", Value::from("ID of device")),
                (
                    "examples",
                    Value::List(
                        ["battery1", "ev1", "inverter1", "dishwasher"]
                            .into_iter()
                            .map(Value::from)
                            .collect(),
                    ),
                ),
            ]),
        ),
    )
}

/// `devicebasesettings.py:DevicesBaseSettings`.
#[must_use]
pub fn devices_base_settings() -> std::sync::Arc<eos_pydantic::schema::ModelClass> {
    static CLASS: std::sync::OnceLock<std::sync::Arc<eos_pydantic::schema::ModelClass>> =
        std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_devices_base_settings))
}

/// Declares the class of [`devices_base_settings`], once per process.
fn build_devices_base_settings() -> std::sync::Arc<eos_pydantic::schema::ModelClass> {
    devices_base_settings_builder("DevicesBaseSettings").build()
}
