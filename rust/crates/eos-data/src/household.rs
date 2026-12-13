//! measurement/household.py: integrate AC branches only over their common support.
use crate::measurement::{History, Measurement, check_query};
use crate::settings::{field, number, text};
use crate::timestamp::instant_us;
use crate::{DataError, Result};
use eos_measurement::energy::{CoverageStatus, EnergyInterval};
use eos_pydantic::value::Value;
use eos_time::datetime::DateTime;
use std::collections::{BTreeMap, BTreeSet};

struct Branch<'a> {
    history: &'a History,
    rows: Vec<EnergyInterval>,
    role: &'a str,
    sign: f64,
}

fn balance(branches: &[&Branch<'_>], idx: usize, seconds: i64) -> Result<EnergyInterval> {
    let mut boundaries = BTreeMap::new();
    let mut methods = BTreeSet::from(["ac_balance"]);
    let mut flags = BTreeSet::new();
    let mut ranges = Vec::new();
    let row = |b: &Branch<'_>| b.rows.get(idx).is_some();
    if branches.is_empty() || branches.iter().any(|b| !row(b)) {
        return Err(DataError::value(
            "Inconsistent measurement support during balance.",
        ));
    }
    let template = &branches[0].rows[idx];
    for branch in branches {
        let item = &branch.rows[idx];
        methods.extend(item.methods.iter().copied());
        flags.extend(item.flags.iter().copied());
        let mut spans = Vec::new();
        for (a, b) in &item.coverage_ranges {
            let (lo, hi) = (instant_us(a)?, instant_us(b)?);
            boundaries.insert(lo, a);
            boundaries.insert(hi, b);
            spans.push((lo, hi));
        }
        ranges.push(spans);
    }
    let times: Vec<_> = boundaries.into_iter().collect();
    let mut support = Vec::new();
    let mut total = 0.0;
    let mut coverage = 0.0;
    for pair in times.windows(2) {
        let ((lo, a), (hi, b)) = (pair[0], pair[1]);
        if !ranges.iter().all(|spans| {
            let pos = spans.partition_point(|(_, end)| *end <= lo);
            spans.get(pos).is_some_and(|(x, y)| *x <= lo && hi <= *y)
        }) {
            continue;
        }
        for branch in branches {
            let part = branch
                .history
                .convert(a, b, seconds)?
                .into_iter()
                .next()
                .ok_or_else(inconsistent)?;
            total += branch.sign * part.energy_wh.ok_or_else(inconsistent)?;
            methods.extend(part.methods);
            flags.extend(part.flags);
        }
        coverage += elapsed(hi - lo);
        support.push((a.clone(), b.clone()));
    }
    let complete = (coverage - elapsed(instant_us(&template.end)? - instant_us(&template.start)?))
        .abs()
        < 1e-6;
    if coverage > 0.0 && total < -1e-6 {
        flags.insert("negative_balance");
    }
    Ok(EnergyInterval {
        start: template.start.clone(),
        end: template.end.clone(),
        energy_wh: complete.then_some(total),
        observed_energy_wh: (coverage > 0.0).then_some(total),
        coverage_seconds: coverage,
        coverage_status: if complete {
            CoverageStatus::Complete
        } else if coverage > 0.0 {
            CoverageStatus::Partial
        } else if flags.is_empty() {
            CoverageStatus::Missing
        } else {
            CoverageStatus::Invalid
        },
        methods: methods.into_iter().collect(),
        flags: flags.into_iter().collect(),
        coverage_ranges: support,
    })
}

fn inconsistent() -> DataError {
    DataError::value("Inconsistent measurement support during balance.")
}
#[allow(clippy::cast_precision_loss)] // bounded by the 31-day query
fn elapsed(us: i64) -> f64 {
    us as f64 / 1e6
}

impl Measurement {
    /// Measurement.household_intervals in site, household, base order.
    ///
    /// # Errors
    /// Missing balance, invalid channel, query or inconsistent coverage.
    pub fn household_intervals(
        &mut self,
        start: &DateTime,
        end: &DateTime,
        seconds: i64,
    ) -> Result<Vec<(&'static str, Vec<EnergyInterval>)>> {
        let household = self.settings.household.clone();
        let Value::List(items) = field(&household, "inputs") else {
            return Err(DataError::value("No household balance configured."));
        };
        check_query(start, end, seconds)?;
        let keys = items
            .iter()
            .map(|v| text(v, "key").map(str::to_owned))
            .collect::<Result<Vec<_>>>()?;
        let histories = self.histories(&keys, start, end)?;
        let mut branches = Vec::new();
        let mut cells = 0usize;
        for (key, v) in keys.iter().zip(items) {
            let history = histories.get(key).ok_or_else(inconsistent)?;
            let role = text(v, "role")?;
            let sign = number(v, "polarity")?
                * if matches!(role, "ev" | "device") {
                    -1.0
                } else {
                    1.0
                };
            let rows = history.convert(start, end, seconds)?;
            cells = cells.saturating_add(rows.len());
            if cells > 2_000_000 {
                return Err(DataError::not_supported("Too many household intervals"));
            }
            branches.push(Branch {
                history,
                rows,
                role,
                sign,
            });
        }
        let mut out = Vec::new();
        for name in ["site", "household", "base"] {
            let selected: Vec<_> = branches
                .iter()
                .filter(|b| match name {
                    "site" => !matches!(b.role, "ev" | "device"),
                    "household" => b.role != "device",
                    _ => true,
                })
                .collect();
            let size = selected.first().ok_or_else(inconsistent)?.rows.len();
            out.push((
                name,
                (0..size)
                    .map(|i| balance(&selected, i, seconds))
                    .collect::<Result<_>>()?,
            ));
        }
        Ok(out)
    }
}
