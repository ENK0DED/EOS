//! prediction/pvforecastabc.py records and provider selection. pvforecast.py's
//! plane settings, computed fields and registry live in eos-providersettings.
pub mod akkudoktor;
pub mod forecastsolar;
pub mod homeassistant;
pub mod pvnode;
pub mod records;
pub mod solcast;
pub mod vrm;

use eos_data::{
    DataError, Result,
    foreign::{kind, unread},
    record::RecordClass,
    sequence::DataSequence,
};
use eos_loadfeed::support::*;
use eos_pydantic::{
    schema::{Field, Type},
    value::{ModelInstance, Value},
};
use eos_time::{datetime::DateTime, datetimeutil::Input, parsing, pystr, tz::TzArg};

/// AC power in watts.
pub const AC: &str = "pvforecast_ac_power";
/// DC power in watts.
pub const DC: &str = "pvforecast_dc_power";
/// PVForecastProvider.enabled.
pub fn enabled(settings: &ModelInstance, id: &str) -> bool {
    settings.get("provider").and_then(Value::as_str_like) == Some(id)
}
/// PVForecastDataRecord or the remote Akkudoktor subclass.
pub fn record_class(akku: bool) -> RecordClass {
    let mut class = RecordClass::new(
        if akku {
            "PVForecastAkkudoktorDataRecord"
        } else {
            "PVForecastDataRecord"
        },
        None,
        &[],
        |mut b| {
            b = b.module(if akku {
                "akkudoktoreos.prediction.pvforecastakkudoktor"
            } else {
                "akkudoktoreos.prediction.pvforecastabc"
            });
            for (key, description) in [(DC, "Total DC power (W)."), (AC, "Total AC power (W).")] {
                b = b.field(
                    key,
                    Type::optional(Type::Float),
                    Field::default(Value::None).description(description),
                );
            }
            if akku { akkudoktor::extend(b) } else { b }
        },
    );
    class.measured = akku.then_some((akkudoktor::MEASURED, &[AC, DC]));
    class
}
/// Configuration shared by the services that accept plane geometry.
pub struct PlaneInputs<'a> {
    /// Validated PVForecastCommonSettings.
    pub settings: &'a ModelInstance,
    /// Configured latitude.
    pub latitude: Option<f64>,
    /// Configured longitude.
    pub longitude: Option<f64>,
    /// Location zone.
    pub zone: Option<&'a str>,
}
impl PlaneInputs<'_> {
    fn planes(&self) -> Result<&[Value]> {
        let planes = list(section(self.settings, "planes")?);
        if planes.len() > 64 {
            return Err(limit());
        }
        Ok(planes)
    }
}
fn text<'a>(obj: &'a Value, k: &str) -> &'a str {
    field(obj, k).as_str_like().unwrap_or("")
}
fn power(v: &Value) -> Result<f64> {
    if let Value::Str(s) = v {
        return pystr::float(s).map_err(|e| unread("A number", v, e));
    }
    number(v).ok_or_else(|| {
        DataError::type_error(format!(
            "float() argument must be a string or a real number, not '{}'",
            v.type_name()
        ))
    })
}
fn truth(v: &Value) -> bool {
    match v {
        Value::None => false,
        Value::List(l) => !l.is_empty(),
        Value::Dict(d) => !d.is_empty(),
        Value::Str(s) => !s.is_empty(),
        _ => number(v) != Some(0.),
    }
}
fn object<'a>(v: &'a Value, method: &str) -> Result<&'a eos_pydantic::value::Dict> {
    match v {
        Value::Dict(d) => Ok(d),
        _ => Err(DataError::new(
            "AttributeError",
            format!("'{}' object has no attribute '{method}'", v.type_name()),
        )),
    }
}
fn rows(v: &Value) -> Result<&[Value]> {
    match v {
        Value::List(items) if items.len() > MAX_ROWS => Err(limit()),
        Value::List(items) => Ok(items),
        Value::Dict(_) | Value::Str(_) => Ok(&[]),
        _ => Err(DataError::type_error(format!(
            "'{}' object is not iterable",
            v.type_name()
        ))),
    }
}
fn date(v: &Value, zone: Option<&str>) -> Result<DateTime> {
    let input = match v {
        Value::None => Input::None,
        Value::Int(i) => Input::Int(i.as_i64().ok_or_else(limit)?),
        Value::Float(f) => Input::Float(*f),
        Value::Str(s) if s.len() <= 256 => Input::Str(s.clone()),
        Value::Bool(b) => Input::Bool(*b),
        Value::Str(_) => return Err(limit()),
        other => {
            return Err(DataError::value(format!(
                "Unsupported date input type: <class '{}'>",
                other.type_name()
            )));
        }
    };
    datetime(input, zone).map_err(|e| unread("A time", v, e))
}
/// _to_utc_datetime in PVNode and Forecast.Solar. Explicit offsets take precedence.
fn wall_time(stamp: &Value, zone: &TzArg) -> Result<DateTime> {
    let text = stamp.str();
    let s = pystr::strip(&text);
    if s.len() > 256 {
        return Err(limit());
    }
    let offset = matches!(
        s.as_bytes(),
        [.., b'+' | b'-', h1, h2, b':', m1, m2] | [.., b'+' | b'-', h1, h2, m1, m2]
            if [h1,h2,m1,m2].iter().all(|b| b.is_ascii_digit())
    );
    if s.ends_with(['Z', 'z']) || offset {
        return datetime(Input::Str(s.into()), None);
    }
    let parsing::Value::DateTime(dt) = parsing::parse(
        s,
        &parsing::Options {
            tz: zone.clone(),
            strict: true,
        },
    )?
    else {
        return Err(DataError::value(format!(
            "Expected a datetime, got {}",
            kind(stamp)
        )));
    };
    datetime(Input::Str(dt.isoformat('T')?), None)
}
fn write(seq: &mut DataSequence, dt: &DateTime, dc: f64, ac: f64) -> Result<()> {
    seq.update_value(dt, vec![(AC.into(), ac.into()), (DC.into(), dc.into())])
}
