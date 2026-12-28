//! Records of the tail lookahead in the solution.
//!
//! Port of `TailPlanSlot` and `TailDiagnostics` of
//! `akkudoktoreos/optimization/solutionmodel.py`, pydantic models there. Their fields are
//! plain numbers and strings: pydantic turns the numpy floats the tail gives into Python
//! floats, which keep their bits (also `-0.0`), so the structs here hold `f64` and `i64`.
//! The two flags of [`TailPlanSlot`] are `int()` of a float of the action table, which can
//! be any Python int: they are `f64` holding that int exactly.
//! The other models of the module describe the solution of the optimizer and are not part
//! of the objective.

/// One slot of the optimal battery path inside the tail (diagnostic, never a control).
///
/// The fields are those of the tail plan of the former optimizer; `hour_from_start`
/// counts from the start of the control horizon's slot 0. [`TailPlanSlot::default`] has
/// the defaults of the two fields that have one (`alternative_action`,
/// `decision_margin_euro`); the others are required in the reference and 0 here.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(
    missing_docs,
    reason = "the fields of the pydantic model, without descriptions"
)]
pub struct TailPlanSlot {
    pub slot: i64,
    pub hour_from_start: f64,
    pub action: String,
    pub alternative_action: String,
    pub decision_margin_euro: f64,
    pub soc_start_percentage: f64,
    pub soc_end_percentage: f64,
    pub pv_wh: f64,
    pub load_wh: f64,
    pub grid_import_wh: f64,
    pub grid_export_wh: f64,
    pub battery_charge_wh: f64,
    pub battery_discharge_wh: f64,
    pub import_price_euro_per_kwh: f64,
    pub feed_in_tariff_euro_per_kwh: f64,
    pub slot_value_euro: f64,
    pub remaining_value_euro: f64,
    pub ac_charge_factor: f64,
    /// `int()` of the flag of the action, an integral float (`1e20` for a flag of `1e20`).
    pub dc_charge_allowed: f64,
    /// `int(discharge > 0.0)` of the discharge ceiling of the action: 0.0 or 1.0.
    pub discharge_allowed: f64,
    pub battery_grid_export_factor: f64,
}

/// Forecast summary of the tail. [`TailDiagnostics::default`] is `TailDiagnostics()`.
#[derive(Debug, Clone, PartialEq, Default)]
#[allow(
    missing_docs,
    reason = "the fields of the pydantic model, without descriptions"
)]
pub struct TailDiagnostics {
    pub slots: i64,
    pub slot_hours: f64,
    pub soc_grid_points: i64,
    pub min_import_price_euro_per_kwh: f64,
    pub max_import_price_euro_per_kwh: f64,
    pub min_feed_in_tariff_euro_per_kwh: f64,
    pub max_feed_in_tariff_euro_per_kwh: f64,
    pub negative_import_price_slots: i64,
    pub positive_battery_export_slots: i64,
}
