//! Start slot candidates of household appliances.
//!
//! Port of `akkudoktoreos/optimization/search/appliances.py`. An appliance has one start
//! slot per cycle, chosen from the allowed slots of that cycle with a minimum gap to the
//! previous cycle.

use crate::error::Error;
use crate::settings::{ApplianceSchedule, keeps_gap_after, keeps_gap_before};

/// Returns an upper bound of the number of start combinations of all cycles.
///
/// Port of `appliances.py:joint_size`. The reference multiplies Python ints, which do not
/// overflow; here the product saturates at `u128::MAX`, far above every limit it is
/// compared with.
///
/// # Errors
///
/// What [`ApplianceSchedule::runnable`] returns.
pub fn joint_size(schedule: &ApplianceSchedule, cycles: usize) -> Result<u128, Error> {
    let (count, windows) = schedule.runnable(cycles)?;
    Ok(windows.iter().take(count).fold(1_u128, |product, window| {
        let length = u128::try_from(window.len().max(1)).expect("a length");
        product.saturating_mul(length)
    }))
}

/// Returns every feasible combination of start slots of the cycles of an appliance.
///
/// Port of `appliances.py:joint_rows`: depth first, the slots of each window in their
/// order; a cycle that cannot run is -1.
///
/// # Errors
///
/// What [`ApplianceSchedule::runnable`] returns.
pub fn joint_rows(schedule: &ApplianceSchedule, cycles: usize) -> Result<Vec<Vec<i64>>, Error> {
    let (count, windows) = schedule.runnable(cycles)?;
    let mut rows = Vec::new();
    let mut prefix = Vec::with_capacity(cycles);
    extend(
        schedule,
        &windows,
        count,
        cycles,
        &mut prefix,
        None,
        &mut rows,
    );
    Ok(rows)
}

/// The recursion of [`joint_rows`].
fn extend(
    schedule: &ApplianceSchedule,
    windows: &[Vec<i64>],
    count: usize,
    cycles: usize,
    prefix: &mut Vec<i64>,
    previous: Option<i64>,
    rows: &mut Vec<Vec<i64>>,
) {
    let cycle = prefix.len();
    if cycle == cycles {
        rows.push(prefix.clone());
        return;
    }
    if cycle >= count {
        prefix.push(-1);
        extend(schedule, windows, count, cycles, prefix, previous, rows);
        prefix.pop();
        return;
    }
    for &start in &windows[cycle] {
        if previous
            .is_some_and(|previous| !keeps_gap_after(start, previous, schedule.min_gap_slots))
        {
            continue;
        }
        prefix.push(start);
        extend(schedule, windows, count, cycles, prefix, Some(start), rows);
        prefix.pop();
    }
}

/// Returns the rows in which only one cycle moves to another feasible start slot.
///
/// Port of `appliances.py:cycle_rows`.
///
/// # Errors
///
/// What [`ApplianceSchedule::runnable`] returns (its cycles are those of `current`, so
/// every cycle it lets run has its entry).
pub fn cycle_rows(
    schedule: &ApplianceSchedule,
    current: &[i64],
    cycle: usize,
) -> Result<Vec<Vec<i64>>, Error> {
    let (count, windows) = schedule.runnable(current.len())?;
    if cycle >= count {
        return Ok(Vec::new());
    }
    let mut options = windows[cycle].clone();
    if cycle > 0 {
        let before = current[cycle - 1];
        options.retain(|&slot| keeps_gap_after(slot, before, schedule.min_gap_slots));
    }
    if cycle + 1 < count {
        let after = current[cycle + 1];
        options.retain(|&slot| keeps_gap_before(slot, after, schedule.min_gap_slots));
    }
    let own = current[cycle];
    Ok(options
        .into_iter()
        .filter(|&start| start != own)
        .map(|start| {
            let mut row = current.to_vec();
            row[cycle] = start;
            row
        })
        .collect())
}
