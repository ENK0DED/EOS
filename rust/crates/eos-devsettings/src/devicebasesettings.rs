//! `devices/settings/devicebasesettings.py`: the device id every device settings class has.

use eos_pydantic::schema::{Field, ModelBuilder, Type};
use eos_pydantic::value::{PyErrorValue, Value};

use crate::common::{os_random, settings_base, str_dict};

/// `string.ascii_letters + string.digits`, the alphabet of [`device_default_id`].
pub const DEVICE_ID_ALPHABET: &str =
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// The length of a drawn device id.
pub const DEVICE_ID_LENGTH: usize = 10;

/// `devicebasesettings.py:device_default_id` with the random source as an argument.
///
/// `secrets.choice(alphabet)` is `alphabet[_randbelow(62)]`, and `SystemRandom` draws below
/// 62 by rejection: `getrandbits(6)`, the top six bits of one byte of `os.urandom(1)`,
/// until they are below 62 (bytes 248 to 255 are drawn again). `random_byte` returns the
/// next byte of `os.urandom(1)` or its error.
///
/// # Errors
///
/// The first error of `random_byte`.
pub fn device_default_id_from<E>(
    mut random_byte: impl FnMut() -> Result<u8, E>,
) -> Result<String, E> {
    let alphabet = DEVICE_ID_ALPHABET.as_bytes();
    let mut id = String::with_capacity(DEVICE_ID_LENGTH);
    for _ in 0..DEVICE_ID_LENGTH {
        loop {
            let bits = usize::from(random_byte()? >> 2);
            if let Some(&letter) = alphabet.get(bits) {
                id.push(char::from(letter));
                break;
            }
        }
    }
    Ok(id)
}

/// `devicebasesettings.py:device_default_id`: ten ASCII letters and digits drawn with
/// `secrets.choice` from the random source of the operating system.
///
/// The bytes come from `/dev/urandom` ([`crate::common::os_random`]); Python's `os.urandom`
/// calls `getrandom(2)` first, which reads the same source.
///
/// # Errors
///
/// The `OSError` of a random source that cannot be read, as Python raises it.
pub fn device_default_id() -> Result<String, PyErrorValue> {
    let mut buffer = [0u8; 64];
    let mut position = buffer.len();
    device_default_id_from(|| {
        if position == buffer.len() {
            os_random(&mut buffer)?;
            position = 0;
        }
        let byte = buffer[position];
        position += 1;
        Ok(byte)
    })
}

/// The default factory of `device_id`: the drawn id, or the `OSError` of the random
/// source, which propagates out of `model_validate` as Python's does.
fn device_id_factory() -> Result<Value, PyErrorValue> {
    device_default_id().map(Value::from)
}

/// `class <name>(DevicesBaseSettings)`: the configuration and the field `device_id` of
/// `devicebasesettings.py:DevicesBaseSettings`, for a subclass to append its own fields to.
/// The class is a subclass of [`devices_base_settings`]: an instance of it passes where
/// `DevicesBaseSettings` is expected, as pydantic keeps it.
#[must_use]
pub fn devices_base_settings_builder(name: &str) -> ModelBuilder {
    base_builder(name).subclass_of(&devices_base_settings())
}

/// The declaration of `DevicesBaseSettings` under a name.
fn base_builder(name: &str) -> ModelBuilder {
    settings_base(name).field(
        "device_id",
        Type::Str,
        Field::try_factory("device_default_id", device_id_factory).json_schema_extra(str_dict(
            vec![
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
            ],
        )),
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
    base_builder("DevicesBaseSettings").build()
}
