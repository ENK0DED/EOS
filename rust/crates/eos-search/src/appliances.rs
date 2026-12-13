//! Start slot candidates of household appliances.
//!
//! Port of `akkudoktoreos/optimization/search/appliances.py`. An appliance has one start
//! slot per cycle, chosen from the allowed slots of that cycle with a minimum gap to the
//! previous cycle.

use eos_time::pyint::BigInt;

use crate::error::Error;
use crate::settings::{ApplianceSchedule, keeps_gap_after, keeps_gap_before};

/// Returns an upper bound of the number of start combinations of all cycles.
///
/// Port of `appliances.py:joint_size`: the product of the lengths of the windows (at least
/// 1 each) as a Python int, of any size.
///
/// # Errors
///
/// What [`ApplianceSchedule::runnable`] returns.
pub fn joint_size(schedule: &ApplianceSchedule, cycles: usize) -> Result<BigInt, Error> {
    let (count, windows) = schedule.runnable(cycles)?;
    Ok(windows
        .iter()
        .take(count)
        .fold(BigInt::from(1), |product, window| {
            // A length of a vector is below 2^63.
            let length = i64::try_from(window.len().max(1)).expect("a length");
            product.mul_i64(length)
        }))
}

/// The depth of the recursion of `appliances.py:joint_rows` at which Python raises
/// `RecursionError`: its inner function `extend` is called once per cycle and once more
/// for the full row, and the call for a prefix of 998 cycles is frame 1001 for a call
/// from a script (the script, `joint_rows`, then `extend` for the prefixes of 0 to 998
/// cycles; Python 3.13's limit is 1000 frames). Measured: 997 cycles give their rows,
/// 998 raise.
pub const RECURSION_DEPTH: usize = 998;

/// Returns every feasible combination of start slots of the cycles of an appliance.
///
/// Port of `appliances.py:joint_rows`: depth first, the slots of each window in their
/// order; a cycle that cannot run is -1. The recursion of the reference is a loop here;
/// where the reference would call itself for a prefix of [`RECURSION_DEPTH`] cycles it
/// raises `RecursionError`, which is that of a call from a script.
///
/// # Errors
///
/// What [`ApplianceSchedule::runnable`] returns; `RecursionError("maximum recursion depth
/// exceeded")` for a row that reaches [`RECURSION_DEPTH`] cycles.
pub fn joint_rows(schedule: &ApplianceSchedule, cycles: usize) -> Result<Vec<Vec<i64>>, Error> {
    let (count, windows) = schedule.runnable(cycles)?;
    let mut rows = Vec::new();
    let mut prefix: Vec<i64> = Vec::new();
    // Per active call of `extend` (its cycle is its position), the next option to try.
    let mut next: Vec<usize> = Vec::new();
    let mut calling = true;
    loop {
        if calling {
            calling = false;
            let cycle = prefix.len();
            if cycle >= RECURSION_DEPTH {
                return Err(Error::Recursion(
                    "maximum recursion depth exceeded".to_owned(),
                ));
            }
            if cycle == cycles {
                rows.push(prefix.clone());
            } else {
                next.push(0);
            }
        }
        // Resume the innermost call: drop the start its last callee added.
        let Some(cycle) = next.len().checked_sub(1) else {
            break;
        };
        prefix.truncate(cycle);
        let position = next[cycle];
        if cycle >= count {
            if position == 0 {
                next[cycle] = 1;
                prefix.push(-1);
                calling = true;
            } else {
                next.pop();
            }
            continue;
        }
        let window = &windows[cycle];
        let previous = cycle.checked_sub(1).map(|before| prefix[before]);
        let option = (position..window.len()).find(|&option| {
            previous.is_none_or(|previous| {
                keeps_gap_after(window[option], previous, schedule.min_gap_slots)
            })
        });
        if let Some(option) = option {
            next[cycle] = option + 1;
            prefix.push(window[option]);
            calling = true;
        } else {
            next.pop();
        }
    }
    Ok(rows)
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
