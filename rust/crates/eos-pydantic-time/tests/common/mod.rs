//! The golden form of pydantic's values and outcomes with dates
//! (`parity/pydantictimecodec.py` on top of `parity/pydanticcodec.py`), the process of a
//! call (`ctx` of `parity/targets/datetimeutil.py`) and the replay of the functions of
//! `parity/targets/pydantictime*.py`.

#![allow(dead_code)] // each test file uses some of them

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use eos_parity::{Call, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::errors::ValidationError;
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::ModelClass;
use eos_pydantic::serialize::{self, DumpOptions, SerializationError};
use eos_pydantic::value::{
    Dict, EnumClass, EnumKind, Int, ModelInstance, Value, py_set, try_py_eq,
};
use eos_pydantic_time::objects::{
    DateObject, DateTimeObject, DurationObject, TimeObject, ZoneObject, from_date, from_datetime,
    from_duration, from_time, from_zone,
};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetime::{Date, DateClass, DateTime, DtClass, Naive, Time, TimeClass};
use eos_time::duration::{DurClass, Duration};
use eos_time::timedelta::{Num, TimeDelta};
use eos_time::tz::{self, Tz, ZoneClass};
use eos_time::tzdb::TzSource;
use num_bigint::BigInt;

/// `START` of the datetimeutil target: the start of the modelled process.
const START: i64 = 1_718_446_830_123_456;

/// Why the replay skips a recorded call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// An input the decoder has no Rust value for ([`NoRustForm`] with this text).
    NoRustForm(&'static str),
}

/// A recorded call the replay does not compare.
pub struct Skip {
    /// The case, e.g. `pydantic/time/any_field/dumps`.
    pub case: &'static str,
    /// The label of the call.
    pub label: &'static str,
    /// Why.
    pub reason: SkipReason,
}

/// Every call the replays skip, with the reason. A replay fails if it skips a call this
/// list does not name, or does not skip one it names.
pub const SKIPS: &[Skip] = &[
    Skip {
        case: "pydantic/time/any_field/dumps",
        label: "AnyField object pendulum years beyond the days",
        reason: SkipReason::NoRustForm(WIDE_DAYS),
    },
    Skip {
        case: "pydantic/time/datetime/validate",
        label: "DatetimeField UTC python object pendulum years beyond the days",
        reason: SkipReason::NoRustForm(WIDE_DAYS),
    },
];

/// The calls of the counting field serializer of `CountField` since the replay of a call
/// of `dumps` began (`_SERIALIZER_CALLS` of the target).
pub static SERIALIZER_CALLS: AtomicI64 = AtomicI64::new(0);

/// The replay of one case: its report and the calls it skipped by [`SKIPS`].
struct Replay {
    name: String,
    report: Report,
    skipped: Vec<&'static str>,
}

impl Replay {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            report: Report::new(),
            skipped: Vec::new(),
        }
    }

    fn entry(&self, call: &Call) -> Option<&'static Skip> {
        SKIPS
            .iter()
            .find(|skip| skip.case == self.name && skip.label == call.label)
    }

    /// Skips `call`, whose input has no Rust form; [`SKIPS`] must name it with that reason.
    fn no_rust_form(&mut self, call: &Call, error: &NoRustForm) {
        let skip = self.entry(call).unwrap_or_else(|| {
            panic!("{} {:?}: {} (not in SKIPS)", self.name, call.label, error.0)
        });
        assert!(
            matches!(skip.reason, SkipReason::NoRustForm(reason) if reason == error.0),
            "{} {:?}: SKIPS gives {:?}, the decoder {:?}",
            self.name,
            call.label,
            skip.reason,
            error.0
        );
        call.skip(&error.0);
        self.skipped.push(skip.label);
    }

    fn add(&mut self, outcome: Result<(), eos_parity::Mismatch>) {
        self.report.add(outcome);
    }

    /// Finishes the report, then checks that the replay skipped exactly the calls
    /// [`SKIPS`] names for its case.
    fn finish(self) {
        self.report.finish();
        let mut expected: Vec<&str> = SKIPS
            .iter()
            .filter(|skip| skip.case == self.name)
            .map(|skip| skip.label)
            .collect();
        let mut skipped = self.skipped;
        expected.sort_unstable();
        skipped.sort_unstable();
        assert_eq!(skipped, expected, "{}: the skipped calls", self.name);
    }
}

/// The classes a case names.
pub struct Registry {
    /// The model classes by name.
    pub models: HashMap<String, Arc<ModelClass>>,
    /// The enum classes by name (`ENUMS` of `parity/targets/pydantictime.py`).
    pub enums: HashMap<String, Arc<EnumClass>>,
}

impl Default for Registry {
    fn default() -> Self {
        let enums = [
            EnumClass::new("Hour", EnumKind::IntMixin, vec![("NOON", Value::from(12))]),
            EnumClass::new(
                "Text",
                EnumKind::StrEnum,
                vec![
                    ("TIME", Value::from("12:34")),
                    ("STAMP", Value::from("2024-01-01T00:00:00Z")),
                    ("BAD", Value::from("not a time")),
                ],
            ),
            EnumClass::new(
                "Label",
                EnumKind::StrMixin,
                vec![
                    ("DAY", Value::from("2024-01-01")),
                    ("BAD", Value::from("not a time")),
                ],
            ),
            EnumClass::new("Plain", EnumKind::Plain, vec![("NOON", Value::from(12))]),
        ];
        Self {
            models: HashMap::new(),
            enums: enums
                .into_iter()
                .map(|class| (class.name.clone(), class))
                .collect(),
        }
    }
}

impl Registry {
    /// Adds model classes.
    pub fn add(&mut self, classes: &[&Arc<ModelClass>]) {
        for class in classes {
            self.models.insert(class.name.clone(), Arc::clone(class));
        }
    }

    /// Returns the model class of the given name.
    pub fn model(&self, name: &str) -> &Arc<ModelClass> {
        self.models
            .get(name)
            .unwrap_or_else(|| panic!("no model {name}"))
    }
}

/// An exception other than `ValidationError`, for comparing with a recorded raise.
#[derive(Debug)]
pub struct Raised {
    class: &'static str,
    message: String,
}

impl std::fmt::Display for Raised {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl eos_numeric::PyException for Raised {
    fn class_name(&self) -> &'static str {
        self.class
    }
}

/// The error of a dump or of `ValidationError.json()` as the exception Python raises.
fn serialization_raised(error: &SerializationError) -> Raised {
    Raised {
        class: error.class,
        message: error.message.clone(),
    }
}

fn raised(error: &eos_pydantic::value::PyErrorValue) -> Raised {
    let class = match error.class.as_str() {
        "ValueError" => "ValueError",
        "TypeError" => "TypeError",
        "AttributeError" => "AttributeError",
        "AssertionError" => "AssertionError",
        "OSError" => "OSError",
        "OverflowError" => "OverflowError",
        "NotImplementedError" => "NotImplementedError",
        _ => "Exception",
    };
    Raised {
        class,
        message: error.message.clone(),
    }
}

// --------------------------------------------------------------------------------------
// The process of a call
// --------------------------------------------------------------------------------------

/// The modelled process of `ctx`: the frozen clock `now`, pendulum's local zone `local`
/// and `TZ` of the C library (`tz`, default `UTC`).
pub fn context(call: &Call) -> Result<Context, Error> {
    let ctx = call.arg("ctx")?;
    let now = ctx.get("now")?.as_i64()?;
    let tz = match ctx.as_map()?.get("tz") {
        Some(tz) => tz.as_str()?.to_owned(),
        None => "UTC".to_owned(),
    };
    let mut context = Context::new(TzSource::Bundled, Environ::tz(&tz), Clock::Frozen(now));
    context.start_us = START;
    context.pendulum_local = match ctx.get("local")? {
        Golden::Null => None,
        local => Some(local.as_str()?.to_owned()),
    };
    Ok(context)
}

// --------------------------------------------------------------------------------------
// Decoding
// --------------------------------------------------------------------------------------

fn int_of(golden: &Golden) -> i64 {
    golden.as_i64().expect("an int")
}

fn str_of(golden: &Golden) -> &str {
    golden.as_str().expect("a str")
}

/// `decode_zone`.
pub fn decode_zone(golden: &Golden) -> Option<Tz> {
    let items = match golden {
        Golden::Null => return None,
        Golden::List(items) => items,
        other => panic!("zone {other:?}"),
    };
    Some(match str_of(&items[0]) {
        "Timezone" => tz::timezone(str_of(&items[1])).expect("a zone"),
        "ZoneInfo" => tz::zone(str_of(&items[1]), ZoneClass::Stdlib).expect("a zone"),
        "FixedTimezone" => tz::fixed(int_of(&items[1]), Some(str_of(&items[2]))),
        "timezone" => tz::std_timezone(
            TimeDelta::from_microseconds(i128::from(int_of(&items[1]))).expect("an offset"),
            match &items[2] {
                Golden::Null => None,
                name => Some(str_of(name).to_owned()),
            },
        ),
        "TzInfo" => {
            tz::core_tz(i32::try_from(int_of(&items[1])).expect("seconds")).expect("an offset")
        }
        other => panic!("unknown zone {other}"),
    })
}

fn fields<const N: usize>(golden: &Golden) -> [i64; N] {
    let list = golden.as_list().expect("fields");
    std::array::from_fn(|i| int_of(&list[i]))
}

/// A recorded input that Python holds and no Rust value can: the replay skips its call
/// with this reason (see [`SKIPS`]), never with a panic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoRustForm(pub String);

/// `NoRustForm` of a pendulum duration whose `days` argument (`days - 365 * years - 30 *
/// months` of the golden form) exceeds 64 bits.
pub const WIDE_DAYS: &str = "the days argument of the pendulum Duration exceeds 64 bits";

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn decode_date_object(tag: &str, items: &[Golden]) -> Result<Option<Value>, NoRustForm> {
    Ok(Some(match tag {
        "datetime" => {
            let [year, month, day, hour, minute, second, microsecond] = fields::<7>(&items[1]);
            let class = match str_of(&items[0]) {
                "stdlib" => DtClass::Stdlib,
                "pendulum" => DtClass::Pendulum,
                _ => DtClass::Pydantic,
            };
            let n = Naive {
                year,
                month: month as u32,
                day: day as u32,
                hour: hour as u32,
                minute: minute as u32,
                second: second as u32,
                microsecond: microsecond as u32,
            };
            from_datetime(DateTime::new(
                n,
                int_of(&items[2]) as u8,
                decode_zone(&items[3]),
                class,
            ))
        }
        "date" => {
            let [year, month, day] = fields::<3>(&items[1]);
            let class = match str_of(&items[0]) {
                "stdlib" => DateClass::Stdlib,
                "pendulum" => DateClass::Pendulum,
                _ => DateClass::Pydantic,
            };
            from_date(Date::new(year, month, day, class).expect("a date"))
        }
        "time" => {
            let [hour, minute, second, microsecond] = fields::<4>(&items[1]);
            let class = match str_of(&items[0]) {
                "stdlib" => TimeClass::Stdlib,
                "pendulum" => TimeClass::Pendulum,
                _ => TimeClass::Eos,
            };
            let mut time = Time::new(
                hour,
                minute,
                second,
                microsecond,
                decode_zone(&items[3]),
                class,
            )
            .expect("a time");
            time.fold = int_of(&items[2]) as u8;
            from_time(time)
        }
        "duration" => {
            let [days, seconds, microseconds, years, months] =
                [1, 2, 3, 4, 5].map(|i| int_of(&items[i]));
            let duration = match str_of(&items[0]) {
                "timedelta" => Duration::timedelta(
                    TimeDelta::from_microseconds(
                        (i128::from(days) * 86_400 + i128::from(seconds)) * 1_000_000
                            + i128::from(microseconds),
                    )
                    .expect("a timedelta"),
                ),
                // `days` holds `365 * years + 30 * months`; the difference is the `days`
                // argument. Python's ints have no bounds: a valid duration may cancel its
                // years with days beyond 64 bits.
                class => Duration::new(
                    Num::Int(
                        i64::try_from(
                            i128::from(days) - 365 * i128::from(years) - 30 * i128::from(months),
                        )
                        .map_err(|_| NoRustForm(WIDE_DAYS.into()))?,
                    ),
                    Num::Int(seconds),
                    Num::Int(microseconds),
                    Num::ZERO,
                    Num::ZERO,
                    Num::ZERO,
                    Num::ZERO,
                    years,
                    months,
                    if class == "pendulum" {
                        DurClass::Pendulum
                    } else {
                        DurClass::Pydantic
                    },
                )
                .map_err(|e| NoRustForm(format!("pendulum.Duration raises in Rust: {e:?}")))?,
            };
            from_duration(duration)
        }
        "zone" => from_zone(decode_zone(&items[0]).expect("a zone")),
        _ => return Ok(None),
    }))
}

/// Returns the value of an encoded input.
///
/// # Errors
///
/// [`NoRustForm`] for an input no Rust value holds.
pub fn decode(golden: &Golden, registry: &Registry) -> Result<Value, NoRustForm> {
    Ok(match golden {
        Golden::Null => Value::None,
        Golden::Bool(b) => Value::Bool(*b),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::Str(text.clone()),
        Golden::Bytes(bytes) => Value::Bytes(bytes.clone()),
        Golden::Map(map) => Value::Dict(Dict::from_str_pairs(
            map.iter()
                .map(|(k, v)| Ok((k.clone(), decode(v, registry)?)))
                .collect::<Result<_, NoRustForm>>()?,
        )),
        Golden::List(items) => {
            let Some((Golden::Str(tag), items)) = items.split_first() else {
                panic!("an untagged list in a golden value");
            };
            if let Some(value) = decode_date_object(tag, items)? {
                return Ok(value);
            }
            let all = |items: &[Golden]| {
                items
                    .iter()
                    .map(|i| decode(i, registry))
                    .collect::<Result<Vec<_>, _>>()
            };
            match tag.as_str() {
                "int" => Value::Int(Int::from_big(
                    str_of(&items[0]).parse::<BigInt>().expect("an int"),
                )),
                "enum" => registry.enums[str_of(&items[0])].member(str_of(&items[1])),
                "list" => Value::List(all(items)?),
                "tuple" => Value::Tuple(all(items)?),
                "set" => Value::Set(py_set(all(items)?)),
                "dict" => {
                    let mut dict = Dict::new();
                    for pair in items {
                        let pair = pair.as_list().expect("a pair");
                        dict.insert(decode(&pair[0], registry)?, decode(&pair[1], registry)?);
                    }
                    Value::Dict(dict)
                }
                "model" => {
                    let class = registry.model(str_of(&items[0]));
                    let dict = items[1]
                        .as_map()
                        .expect("a dict")
                        .iter()
                        .map(|(k, v)| Ok((k.clone(), decode(v, registry)?)))
                        .collect::<Result<_, NoRustForm>>()?;
                    let fields_set = items[2]
                        .as_list()
                        .expect("the fields set")
                        .iter()
                        .map(|f| str_of(f).to_owned())
                        .collect();
                    Value::Model(Box::new(ModelInstance {
                        class: Arc::clone(class),
                        dict,
                        fields_set,
                        extra: None,
                        private: None,
                    }))
                }
                other => panic!("unknown tag {other}"),
            }
        }
        other => panic!("no pydantic value for {other:?}"),
    })
}

// --------------------------------------------------------------------------------------
// Encoding
// --------------------------------------------------------------------------------------

const RESERVED_KEYS: [&str; 5] = ["$f64", "$np", "$nd", "$bytes", "$shared"];

fn tagged(tag: &str, items: impl IntoIterator<Item = Golden>) -> Golden {
    let mut list = vec![Golden::Str(tag.to_owned())];
    list.extend(items);
    Golden::List(list)
}

fn str_map(pairs: &[(String, Value)]) -> Golden {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.clone(), encode(value));
    }
    Golden::Map(map)
}

fn s(text: &str) -> Golden {
    Golden::Str(text.to_owned())
}

fn ints(values: &[i64]) -> Golden {
    Golden::List(values.iter().map(|v| Golden::Int(*v)).collect())
}

/// `encode_zone`.
pub fn encode_zone(zone: Option<&Tz>) -> Golden {
    let Some(zone) = zone else {
        return Golden::Null;
    };
    match zone {
        Tz::Zone(z) => Golden::List(vec![
            s(if z.class == ZoneClass::Pendulum {
                "Timezone"
            } else {
                "ZoneInfo"
            }),
            z.key.as_deref().map_or(Golden::Null, s),
        ]),
        Tz::Fixed(f) => Golden::List(vec![s("FixedTimezone"), Golden::Int(f.offset), s(&f.name)]),
        Tz::Std(t) => {
            let default = tz::std_timezone(t.offset, None).tzname(None);
            let name = zone.tzname(None);
            let us = i64::try_from(t.offset.total_microseconds()).expect("an offset");
            Golden::List(vec![
                s("timezone"),
                Golden::Int(us),
                if name == default {
                    Golden::Null
                } else {
                    name.map_or(Golden::Null, Golden::Str)
                },
            ])
        }
        Tz::Core(c) => Golden::List(vec![s("TzInfo"), Golden::Int(i64::from(c.seconds))]),
    }
}

fn encode_ext(value: &eos_pydantic::value::ExtValue) -> Golden {
    let any = value.0.as_any();
    if let Some(DateTimeObject(dt)) = any.downcast_ref::<DateTimeObject>() {
        let n = dt.n;
        let class = match dt.class {
            DtClass::Stdlib => "stdlib",
            DtClass::Pendulum => "pendulum",
            DtClass::Pydantic => "pydantic",
        };
        return tagged(
            "datetime",
            [
                s(class),
                ints(&[
                    n.year,
                    i64::from(n.month),
                    i64::from(n.day),
                    i64::from(n.hour),
                    i64::from(n.minute),
                    i64::from(n.second),
                    i64::from(n.microsecond),
                ]),
                Golden::Int(i64::from(dt.fold)),
                encode_zone(dt.tz.as_ref()),
            ],
        );
    }
    if let Some(DateObject(d)) = any.downcast_ref::<DateObject>() {
        let class = match d.class {
            DateClass::Stdlib => "stdlib",
            DateClass::Pendulum => "pendulum",
            DateClass::Pydantic => "pydantic",
        };
        return tagged(
            "date",
            [
                s(class),
                ints(&[d.year, i64::from(d.month), i64::from(d.day)]),
            ],
        );
    }
    if let Some(TimeObject(t)) = any.downcast_ref::<TimeObject>() {
        let class = match t.class {
            TimeClass::Stdlib => "stdlib",
            TimeClass::Pendulum => "pendulum",
            TimeClass::Eos => "eos",
        };
        return tagged(
            "time",
            [
                s(class),
                ints(&[
                    i64::from(t.hour),
                    i64::from(t.minute),
                    i64::from(t.second),
                    i64::from(t.microsecond),
                ]),
                Golden::Int(i64::from(t.fold)),
                encode_zone(t.tz.as_ref()),
            ],
        );
    }
    if let Some(DurationObject { duration: d, .. }) = any.downcast_ref::<DurationObject>() {
        let class = match d.class {
            DurClass::Timedelta => "timedelta",
            DurClass::Pendulum => "pendulum",
            DurClass::Pydantic => "pydantic",
            DurClass::Interval => "interval",
        };
        let (years, months) = if d.class == DurClass::Timedelta {
            (0, 0)
        } else {
            (d.years(), d.months())
        };
        return tagged(
            "duration",
            [
                s(class),
                // The fields of the `timedelta` itself, not pendulum's signed remainders.
                Golden::Int(d.td.days()),
                Golden::Int(d.td.seconds()),
                Golden::Int(d.td.microseconds()),
                Golden::Int(years),
                Golden::Int(months),
            ],
        );
    }
    if let Some(ZoneObject(z)) = any.downcast_ref::<ZoneObject>() {
        return tagged("zone", [encode_zone(Some(z))]);
    }
    panic!("no golden form for {}", value.0.repr())
}

/// Returns a value in its golden form.
pub fn encode(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(b) => Golden::Bool(*b),
        Value::Int(Int::Small(int)) => Golden::Int(*int),
        Value::Int(int) => tagged("int", [Golden::Str(int.to_string())]),
        Value::Float(float) => Golden::Float(*float),
        Value::Str(text) => Golden::Str(text.clone()),
        Value::Bytes(bytes) => Golden::Bytes(bytes.clone()),
        Value::List(items) => tagged("list", items.iter().map(encode)),
        Value::Tuple(items) => tagged("tuple", items.iter().map(encode)),
        Value::Set(items) => tagged("set", items.iter().map(encode)),
        Value::FrozenSet(items) => tagged("frozenset", items.iter().map(encode)),
        Value::Dict(dict) => {
            if dict
                .iter()
                .all(|(k, _)| matches!(k, Value::Str(s) if !RESERVED_KEYS.contains(&s.as_str())))
            {
                let mut map = Map::new();
                for (key, item) in dict.iter() {
                    if let Value::Str(key) = key {
                        map.insert(key.clone(), encode(item));
                    }
                }
                Golden::Map(map)
            } else {
                tagged(
                    "dict",
                    dict.iter()
                        .map(|(k, v)| Golden::List(vec![encode(k), encode(v)])),
                )
            }
        }
        Value::Enum(member) => tagged(
            "enum",
            [
                Golden::Str(member.class.name.clone()),
                Golden::Str(member.name().to_owned()),
            ],
        ),
        Value::Model(model) => tagged(
            "model",
            [
                Golden::Str(model.class.name.clone()),
                str_map(&model.dict),
                Golden::List(
                    model
                        .fields_set_sorted()
                        .into_iter()
                        .map(Golden::Str)
                        .collect(),
                ),
                model
                    .extra
                    .as_ref()
                    .map_or(Golden::Null, |extra| str_map(extra)),
            ],
        ),
        Value::Exception(error) => tagged(
            "exception",
            [
                Golden::Str(error.class.clone()),
                Golden::Str(error.message.clone()),
            ],
        ),
        Value::Ext(ext) => encode_ext(ext),
    }
}

/// `error_outcome`: what a caller sees of a `ValidationError`.
///
/// # Errors
///
/// The `ValueError` of `json()`.
pub fn error_outcome(error: &ValidationError) -> Result<Golden, SerializationError> {
    let json = error.json().map_err(|e| SerializationError {
        class: "ValueError",
        message: e.message,
    })?;
    Ok(Golden::map([
        ("title", Golden::Str(error.title.clone())),
        (
            "count",
            Golden::Int(i64::try_from(error.error_count()).expect("few errors")),
        ),
        ("errors", encode(&error.errors())),
        ("str", Golden::Str(error.to_string())),
        ("json", Golden::Str(json)),
    ]))
}

/// `instance_outcome`: the repr, fields set, value and dumps of a model.
///
/// # Errors
///
/// The `PydanticSerializationError` of a dump.
pub fn instance_outcome(instance: &Value) -> Result<Golden, SerializationError> {
    let Value::Model(model) = instance else {
        panic!("not a model: {}", instance.repr());
    };
    let options = DumpOptions::default();
    let dump = serialize::model_dump(instance, &options)?;
    let dump_python_json = serialize::model_dump_json_mode(instance, &options)?;
    let dump_json = serialize::model_dump_json(instance, &options, None)?;
    Ok(Golden::map([
        ("repr", Golden::Str(instance.repr())),
        (
            "fields_set",
            Golden::List(
                model
                    .fields_set_sorted()
                    .into_iter()
                    .map(Golden::Str)
                    .collect(),
            ),
        ),
        ("value", encode(instance)),
        ("dump", encode(&dump)),
        ("dump_python_json", encode(&dump_python_json)),
        ("dump_json", Golden::Str(dump_json)),
    ]))
}

/// The outcome of a validation: `{"ok": ...}`, `{"error": ...}` or the raise.
fn validation_outcome(result: Result<Value, ModelError>) -> Result<Golden, Raised> {
    match result {
        Ok(instance) => instance_outcome(&instance)
            .map(|outcome| Golden::map([("ok", outcome)]))
            .map_err(|e| serialization_raised(&e)),
        Err(ModelError::Validation(error)) => error_outcome(&error)
            .map(|outcome| Golden::map([("error", outcome)]))
            .map_err(|e| serialization_raised(&e)),
        Err(ModelError::Raised(error)) => Err(raised(&error)),
    }
}

fn str_arg<'a>(call: &'a Call, name: &str) -> Result<&'a str, Error> {
    call.arg(name)?.as_str()
}

/// `validate(ctx, model, data, kind)` of one call, or the input that has no Rust form.
fn validate(
    call: &Call,
    registry: &Registry,
) -> Result<Result<Result<Value, ModelError>, NoRustForm>, Error> {
    let class = registry.model(str_arg(call, "model")?);
    let data = call.arg("data")?;
    let python = |strict: Option<bool>| {
        decode(data, registry).map(|value| model::model_validate(class, &value, strict))
    };
    Ok(match str_arg(call, "kind")? {
        "python" => python(None),
        "strict" => python(Some(true)),
        "json" => Ok(model::model_validate_json(class, data.as_str()?, None)),
        _ => Ok(model::model_validate_json(
            class,
            data.as_str()?,
            Some(true),
        )),
    })
}

/// Replays a case of `validate(ctx, model, data, kind)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_validate(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut replay = Replay::new(name);
    for call in &Case::load(name)?.calls {
        let outcome = with_context(context(call)?, || {
            validate(call, registry).map(|result| result.map(validation_outcome))
        })?;
        match outcome {
            Ok(outcome) => replay.add(call.compare_outcome(outcome)),
            Err(no_form) => replay.no_rust_form(call, &no_form),
        }
    }
    replay.finish();
    Ok(())
}

/// Replays a case of `round_trip(ctx, model, data)`: both dumps validated again and
/// compared with `==`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_round_trip(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut replay = Replay::new(name);
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let data = match decode(call.arg("data")?, registry) {
            Ok(data) => data,
            Err(no_form) => {
                replay.no_rust_form(call, &no_form);
                continue;
            }
        };
        let outcome = with_context(context(call)?, || -> Result<Golden, Raised> {
            let first = model::model_validate(class, &data, None).expect("valid data");
            let options = DumpOptions::default();
            let python = serialize::model_dump(&first, &options).expect("a dump");
            let json = serialize::model_dump_json(&first, &options, None).expect("a dump");
            let mut out = Map::new();
            for (key, again) in [
                ("python", model::model_validate(class, &python, None)),
                ("json", model::model_validate_json(class, &json, None)),
            ] {
                let entry = match again {
                    Ok(instance) => Golden::map([
                        (
                            "ok",
                            instance_outcome(&instance).map_err(|e| serialization_raised(&e))?,
                        ),
                        (
                            "equal",
                            Golden::Bool(try_py_eq(&instance, &first).map_err(|e| raised(&e))?),
                        ),
                    ]),
                    Err(ModelError::Validation(error)) => Golden::map([(
                        "error",
                        error_outcome(&error).map_err(|e| serialization_raised(&e))?,
                    )]),
                    Err(ModelError::Raised(error)) => return Err(raised(&error)),
                };
                out.insert(key.to_owned(), entry);
            }
            Ok(Golden::Map(out))
        });
        replay.add(call.compare_outcome(outcome));
    }
    replay.finish();
    Ok(())
}

/// Replays a case of `dumps(ctx, model, data)`: `model_dump(mode="json")` and
/// `model_dump_json()` of the validated data, each with its error as
/// `["raises", class, message]`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_dumps(name: &str, registry: &Registry) -> Result<(), Error> {
    let raises = |error: &SerializationError| {
        Golden::List(vec![
            Golden::Str("raises".into()),
            Golden::Str(error.class.into()),
            Golden::Str(error.message.clone()),
        ])
    };
    let mut replay = Replay::new(name);
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let data = match decode(call.arg("data")?, registry) {
            Ok(data) => data,
            Err(no_form) => {
                replay.no_rust_form(call, &no_form);
                continue;
            }
        };
        SERIALIZER_CALLS.store(0, Ordering::SeqCst);
        let outcome = with_context(context(call)?, || -> Result<Golden, Raised> {
            let instance = match model::model_validate(class, &data, None) {
                Ok(instance) => instance,
                Err(ModelError::Raised(error)) => return Err(raised(&error)),
                Err(ModelError::Validation(error)) => {
                    return Err(Raised {
                        class: "ValidationError",
                        message: error.to_string(),
                    });
                }
            };
            let options = DumpOptions::default();
            let python_json = serialize::model_dump_json_mode(&instance, &options)
                .map_or_else(|e| raises(&e), |dump| encode(&dump));
            let json = serialize::model_dump_json(&instance, &options, None)
                .map_or_else(|e| raises(&e), Golden::Str);
            Ok(Golden::map([("python_json", python_json), ("json", json)]))
        });
        replay.add(call.compare_outcome(outcome));
    }
    replay.finish();
    Ok(())
}

/// Replays a case of `all_dumps(ctx, model, data, construct)`: `model_dump()`,
/// `model_dump(mode="json")` and `model_dump_json()` of the validated data, or of
/// `model_construct(**data)`, each with its error as `["raises", class, message]`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_all_dumps(name: &str, registry: &Registry) -> Result<(), Error> {
    let raises = |error: &SerializationError| {
        Golden::List(vec![
            Golden::Str("raises".into()),
            Golden::Str(error.class.into()),
            Golden::Str(error.message.clone()),
        ])
    };
    let mut replay = Replay::new(name);
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let construct = call.arg("construct")?.as_bool()?;
        let data = match decode(call.arg("data")?, registry) {
            Ok(data) => data,
            Err(no_form) => {
                replay.no_rust_form(call, &no_form);
                continue;
            }
        };
        let outcome = with_context(context(call)?, || -> Result<Golden, Raised> {
            let instance = if construct {
                let Value::Dict(values) = &data else {
                    panic!("model_construct(**data) of a dict: {}", data.repr());
                };
                let values = values
                    .iter()
                    .map(|(key, value)| (key.str(), value.clone()))
                    .collect();
                model::model_construct(class, values).map_err(|e| raised(&e))?
            } else {
                match model::model_validate(class, &data, None) {
                    Ok(instance) => instance,
                    Err(ModelError::Raised(error)) => return Err(raised(&error)),
                    Err(ModelError::Validation(error)) => {
                        return Err(Raised {
                            class: "ValidationError",
                            message: error.to_string(),
                        });
                    }
                }
            };
            let options = DumpOptions::default();
            let python = serialize::model_dump(&instance, &options)
                .map_or_else(|e| raises(&e), |dump| encode(&dump));
            let python_json = serialize::model_dump_json_mode(&instance, &options)
                .map_or_else(|e| raises(&e), |dump| encode(&dump));
            let json = serialize::model_dump_json(&instance, &options, None)
                .map_or_else(|e| raises(&e), Golden::Str);
            Ok(Golden::map([
                ("python", python),
                ("python_json", python_json),
                ("json", json),
            ]))
        });
        replay.add(call.compare_outcome(outcome));
    }
    replay.finish();
    Ok(())
}

/// Replays a case of `annotation_class_repr(name)`: `repr`, `__module__` and `__qualname__`
/// of the class of the annotation `annotation(name)` gives. `ExtType` holds the name
/// (`__qualname__`) and the repr; the module is the part of the repr before the name.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_annotation_class_repr(
    name: &str,
    annotation: fn(&str) -> eos_pydantic::schema::Type,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let eos_pydantic::schema::Type::Ext(ext) = annotation(call.arg("name")?.as_str()?) else {
            panic!("{:?} is no extension type", call.label);
        };
        let repr = ext.class_repr();
        let module = repr
            .strip_prefix("<class '")
            .and_then(|rest| rest.strip_suffix(&format!(".{}'>", ext.name())))
            .unwrap_or_default()
            .to_owned();
        let outcome: Result<Golden, Raised> = Ok(Golden::map([
            ("repr", Golden::Str(repr)),
            ("module", Golden::Str(module)),
            ("qualname", Golden::Str(ext.name().to_owned())),
        ]));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `value_class_repr(ctx, value)`: `repr(type(value))` of a decoded
/// value (`ExtObject::class_repr` for the objects of this crate).
///
/// # Errors
///
/// A case that does not load.
pub fn replay_value_class_repr(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut replay = Replay::new(name);
    for call in &Case::load(name)?.calls {
        let value = match decode(call.arg("value")?, registry) {
            Ok(value) => value,
            Err(no_form) => {
                replay.no_rust_form(call, &no_form);
                continue;
            }
        };
        let outcome: Result<Golden, Raised> = Ok(Golden::Str(value.class_repr()));
        replay.add(call.compare_outcome(outcome));
    }
    replay.finish();
    Ok(())
}

/// Replays a case of `equal(ctx, model, first, second)`: both inputs validated and the
/// instances compared with `==`, which may raise.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_equal(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut replay = Replay::new(name);
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let (first, second) = (call.arg("first")?, call.arg("second")?);
        let decoded =
            decode(first, registry).and_then(|first| Ok((first, decode(second, registry)?)));
        let (first, second) = match decoded {
            Ok(pair) => pair,
            Err(no_form) => {
                replay.no_rust_form(call, &no_form);
                continue;
            }
        };
        let outcome = with_context(context(call)?, || -> Result<bool, Raised> {
            let validated = |data: &Value| match model::model_validate(class, data, None) {
                Ok(instance) => Ok(instance),
                Err(ModelError::Raised(error)) => Err(raised(&error)),
                Err(ModelError::Validation(error)) => Err(Raised {
                    class: "ValidationError",
                    message: error.to_string(),
                }),
            };
            let (a, b) = (validated(&first)?, validated(&second)?);
            try_py_eq(&a, &b).map_err(|e| raised(&e))
        });
        replay.add(call.compare_outcome(outcome));
    }
    replay.finish();
    Ok(())
}

/// Replays a case of `values_equal(ctx, first, second)`: `first == second` of the decoded
/// values, which may raise.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_values_equal(name: &str, registry: &Registry) -> Result<(), Error> {
    let mut replay = Replay::new(name);
    for call in &Case::load(name)?.calls {
        let (first, second) = (call.arg("first")?, call.arg("second")?);
        let decoded =
            decode(first, registry).and_then(|first| Ok((first, decode(second, registry)?)));
        let (first, second) = match decoded {
            Ok(pair) => pair,
            Err(no_form) => {
                replay.no_rust_form(call, &no_form);
                continue;
            }
        };
        let outcome = with_context(context(call)?, || {
            try_py_eq(&first, &second).map_err(|e| raised(&e))
        });
        replay.add(call.compare_outcome(outcome));
    }
    replay.finish();
    Ok(())
}

/// Replays a case of a zone validator `function(value)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_zone_validator(
    name: &str,
    function: fn(Option<&str>) -> eos_time::error::PyResult<Option<String>>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let value = match call.arg("value")? {
            Golden::Null => None,
            other => Some(other.as_str()?.to_owned()),
        };
        // The recorder calls these outside a modelled call, with the bundled zone data.
        let process = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(START));
        let outcome = with_context(process, || {
            function(value.as_deref()).map(|name| name.map_or(Golden::Null, Golden::Str))
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
