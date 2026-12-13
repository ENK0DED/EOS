//! Replays the golden cases of `server/dash/dashsettings.py`
//! (`parity/targets/commonsettings.py`).

mod common;

use common::Raised;
use eos_commonsettings::dashsettings;
use eos_parity::{Case, Error, Report, Value as Golden};

#[test]
fn plan_validate() -> Result<(), Error> {
    common::replay_validate("commonsettings/dash/plan/validate")
}

#[test]
fn common_validate() -> Result<(), Error> {
    common::replay_validate("commonsettings/dash/common/validate")
}

#[test]
fn dash_assign() -> Result<(), Error> {
    common::replay_assign("commonsettings/dash/assign")
}

#[test]
fn dash_constants() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/dash/dash_constants")?.calls {
        let max_len = i64::try_from(dashsettings::EOSDASH_ALIAS_MAX_LEN).unwrap_or(i64::MAX);
        report.add(call.compare_outcome(Ok::<_, Raised>(Golden::List(vec![
            Golden::Str(dashsettings::EOSDASH_MODE_KEY_PREFIX.to_owned()),
            Golden::from(max_len),
            Golden::from(dashsettings::EOSDASH_LINE_WIDTH_MAX),
        ]))));
    }
    report.finish();
    Ok(())
}
