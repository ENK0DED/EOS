//! prediction/loadakkudoktor.py. Hourly load profiles and meter corrections.
use crate::{POWER, support::*};
use eos_data::{DataError, Result, sequence::DataSequence, timestamp::instant_us};
use eos_numeric::py;
use eos_pydantic::value::ModelInstance;
use eos_requests::Transport;
use eos_time::{
    calendar::day_of_year,
    datetime::{DateTime, Units},
    datetimeutil::Input,
    duration::interval,
    timedelta::Num,
};

const MODULE: &str = "prediction.loadakkudoktor";
/// `LOAD_ADJUSTMENT_STALE_DAYS`: load meters older than this correct nothing.
const STALE_DAYS: i64 = 7;
/// LoadAkkudoktor.provider_id.
pub const ID: &str = "LoadAkkudoktor";
/// LoadAkkudoktorAdjusted.provider_id.
pub const ADJUSTED_ID: &str = "LoadAkkudoktorAdjusted";
/// Mean profile power.
pub const MEAN: &str = "loadakkudoktor_mean_power_w";
/// Standard deviation of profile power.
pub const STD: &str = "loadakkudoktor_std_power_w";

/// One mean and standard deviation per hour of each day, in watts.
pub type Profile = Vec<[[f64; 24]; 2]>;

/// LoadAkkudoktor.load_data. Both entries of the bundled NPZ are stored
/// uncompressed, as little-endian C-order float64 NPY v1 arrays.
pub fn load_data(energy: Option<f64>) -> Result<Profile> {
    let energy = energy.ok_or_else(|| {
        let text = concat!(
            "An error occurred while loading data: unsupported operand type(s) for *: ",
            "'float' and 'NoneType'"
        );
        eos_log::error!(MODULE, "{text}");
        DataError::value(text)
    })?;
    let mut bytes =
        include_bytes!("../../../../src/akkudoktoreos/data/load_profiles.npz").as_slice();
    let mut profile = vec![[[0.; 24]; 2]; 366];
    let invalid = || DataError::value("Invalid bundled load profile");
    for (stat, name) in ["yearly_profiles.npy", "yearly_profiles_std.npy"]
        .iter()
        .enumerate()
    {
        let h = bytes.get(..30).ok_or_else(invalid)?;
        if !h.starts_with(b"PK\x03\x04")
            || h[8..10] != [0, 0]
            || !bytes[30..].starts_with(name.as_bytes())
        {
            return Err(invalid());
        }
        let offset = 30
            + usize::from(u16::from_le_bytes([h[26], h[27]]))
            + usize::from(u16::from_le_bytes([h[28], h[29]]));
        let npy = bytes.get(offset..).ok_or_else(invalid)?;
        if !npy.starts_with(b"\x93NUMPY\x01\x00") || npy.len() < 10 {
            return Err(invalid());
        }
        let pos = 10 + usize::from(u16::from_le_bytes([npy[8], npy[9]]));
        let header =
            std::str::from_utf8(npy.get(10..pos).ok_or_else(invalid)?).map_err(|_| invalid())?;
        if !header.contains("'descr': '<f8'")
            || !header.contains("'fortran_order': False")
            || !header.contains("(366, 24)")
        {
            return Err(invalid());
        }
        bytes = npy.get(pos..).ok_or_else(invalid)?;
        for day in &mut profile {
            for w in &mut day[stat] {
                let (raw, rest) = bytes.split_first_chunk::<8>().ok_or_else(invalid)?;
                *w = f64::from_le_bytes(*raw) * energy * 1000.;
                bytes = rest;
            }
        }
    }
    Ok(profile)
}
/// Common load meter period and conversion outcome supplied by measurement.
pub struct Meter<'a> {
    /// First common time.
    pub first: &'a DateTime,
    /// Last common time.
    pub last: &'a DateTime,
    /// Hourly kWh for the interval returned by measurement_window, or the conversion error.
    pub readings: std::result::Result<&'a [f64], &'a str>,
}
/// Whether the common period of the load meters ended too long ago.
fn stale(start: &DateTime, last: &DateTime) -> Result<bool> {
    // compare_datetimes(...).lt uses the integer seconds difference.
    let limit = last.add(&Units {
        days: Num::Int(STALE_DAYS),
        ..Default::default()
    })?;
    Ok(limit.int_timestamp()? < start.int_timestamp()?)
}
/// Log load meters that stopped reporting: as a warning once per `last`, whose exact
/// instant `reported` keeps in microseconds, then as debug.
pub fn report_stale(reported: &mut Option<i64>, last_key: &str, last: &DateTime) -> Result<()> {
    // compare_datetimes(...).equal compares the instants, not the seconds.
    let instant = instant_us(last)?;
    let level = if reported.replace(instant) == Some(instant) {
        eos_log::Level::Debug
    } else {
        eos_log::Level::Warning
    };
    eos_log::log(
        level,
        MODULE,
        format_args!(
            "{ADJUSTED_ID}: load meter '{last_key}' last reported at {}, more than \
             {STALE_DAYS} days ago - no load adjustment.",
            last.str()?
        ),
    );
    Ok(())
}
/// The full hours of the last seven elapsed days, if the period is fresh.
pub fn measurement_window(
    start: &DateTime,
    first: &DateTime,
    last: &DateTime,
) -> Result<Option<(DateTime, DateTime)>> {
    if stale(start, last)? {
        return Ok(None);
    }
    let end = last.start_of("hour")?;
    let mut from = hours(&end, -168)?;
    if from.int_timestamp()? < first.int_timestamp()? {
        from = first.start_of("hour")?;
        if from.int_timestamp()? < first.int_timestamp()? {
            from = hours(&from, 1)?
        }
    }
    Ok((from.int_timestamp()? < end.int_timestamp()?).then_some((from, end)))
}
pub(crate) fn stats(profile: &Profile, date: &DateTime) -> Result<[f64; 2]> {
    let n = &date.n;
    let day = profile
        .get((day_of_year(n.year, n.month, n.day) - 1) as usize)
        .ok_or_else(limit)?;
    Ok([day[0][n.hour as usize], day[1][n.hour as usize]])
}
/// Corrections for weekdays and weekends in that order. Missing hours carry no weight.
pub fn adjustment(
    profile: &Profile,
    from: &DateTime,
    end: &DateTime,
    kwh: &[f64],
) -> Result<[[f64; 24]; 2]> {
    if kwh.len() > 168 {
        return Err(limit());
    }
    let mut sum = [[0.; 24]; 2];
    let mut weights = sum;
    let mut dt = from.clone();
    for &value in kwh {
        if !value.is_nan() {
            let kind = usize::from(dt.day_of_week() >= 5);
            let hour = dt.n.hour as usize;
            let weight = 1. / (interval(&dt, end, false)?.days() + 1) as f64;
            sum[kind][hour] += (value * 1000. - stats(profile, &dt)?[0]) * weight;
            weights[kind][hour] += weight;
        }
        dt = hours(&dt, 1)?;
    }
    for (day, w) in sum.iter_mut().zip(weights) {
        for (x, weight) in day.iter_mut().zip(w) {
            if weight > 0. {
                *x /= weight
            }
        }
    }
    Ok(sum)
}
/// Inputs for both profile providers.
pub struct LoadInputs<'a> {
    /// Validated LoadCommonSettings.
    pub settings: &'a ModelInstance,
    /// Start of the EMS run.
    pub start: &'a DateTime,
    /// Prediction hours.
    pub hours: i64,
    /// Location zone.
    pub zone: Option<&'a str>,
    /// Measurement keys configured for adjustment.
    pub keys: &'a [String],
    /// The common measurement period, when available.
    pub meter: Option<Meter<'a>>,
}
/// Calls for the measurement layer to apply to its failure state.
#[derive(Default)]
pub struct AdjustmentStatus {
    /// Whether keys_common_period was requested.
    pub queried: bool,
    /// The interval supplied to load_total_kwh. On success clear the conversion failure.
    pub window: Option<(DateTime, DateTime)>,
    /// The load meters are too old: call [`report_stale`].
    pub stale: bool,
    /// Conversion error to report instead of clearing it.
    pub failure: Option<String>,
}
// WAITING (eos-data provider)
/// LoadAkkudoktor._update_data.
pub fn update(
    seq: &mut DataSequence,
    i: &LoadInputs<'_>,
    _transport: &dyn Transport,
) -> Result<(DateTime, AdjustmentStatus)> {
    write_profile(seq, i, false)
}

// WAITING (eos-data provider)
/// LoadAkkudoktorAdjusted._update_data, with feedback for the meter service.
pub fn update_adjusted(
    seq: &mut DataSequence,
    i: &LoadInputs<'_>,
    _transport: &dyn Transport,
) -> Result<(DateTime, AdjustmentStatus)> {
    write_profile(seq, i, true)
}

fn write_profile(
    seq: &mut DataSequence,
    i: &LoadInputs<'_>,
    adjusted: bool,
) -> Result<(DateTime, AdjustmentStatus)> {
    let energy = number(field(
        section(i.settings, "loadakkudoktor")?,
        "loadakkudoktor_year_energy_kwh",
    ));
    let profile = load_data(energy)?;
    let mut status = AdjustmentStatus {
        queried: adjusted && !i.keys.is_empty(),
        ..Default::default()
    };
    if adjusted && !status.queried {
        eos_log::info!(
            MODULE,
            "{ADJUSTED_ID}: measurement.load_emr_keys is not configured - no load adjustment."
        );
    }
    if status.queried
        && let Some(m) = &i.meter
    {
        status.stale = stale(i.start, m.last)?;
    }
    let mut correction = [[0.; 24]; 2];
    if status.queried
        && let Some(m) = &i.meter
        && let Some((from, end)) = measurement_window(i.start, m.first, m.last)?
    {
        match m.readings {
            Ok(values) => correction = adjustment(&profile, &from, &end, values)?,
            Err(e) => {
                status.failure = Some(format!(
                    "Load adjustment: load meter energy conversion failed - no adjustment: {e}"
                ))
            }
        }
        status.window = Some((from, end));
    }
    let mut dt = i.start.start_of("day")?;
    let end = hours(i.start, i.hours)?.int_timestamp()?;
    while dt.int_timestamp()? < end {
        let [mean, std] = stats(&profile, &dt)?;
        let power = if adjusted {
            py::max(
                0.,
                mean + correction[usize::from(dt.day_of_week() >= 5)][dt.n.hour as usize],
            )
        } else {
            mean
        };
        seq.update_value(
            &dt,
            vec![
                (POWER.into(), power.into()),
                (MEAN.into(), mean.into()),
                (STD.into(), std.into()),
            ],
        )?;
        dt = hours(&dt, 1)?;
    }
    Ok((datetime(Input::None, i.zone)?, status))
}
