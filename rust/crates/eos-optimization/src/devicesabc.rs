//! The operation modes of `devices/devicesabc.py`.
//!
//! The validators of the module (`validate_efficiency_curve`, `validate_soc_value_steps`,
//! `validate_home_appliance_load_definition`) and `ConsumerScheduleMode` and
//! `ConsumerDeadlinePolicy` are ported in `eos-devsettings` (`devicesabc.rs`), the
//! efficiency curve helpers (`interpolate_efficiency_curve`, `solve_ac_for_dc_energy`,
//! `solve_ac_for_charge_dc_energy`) in `eos-models` (`inverter.rs`).

/// `class BatteryOperationMode(StrEnum)`, its members in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "the members of the Python enum")]
pub enum BatteryOperationMode {
    Idle,
    SelfConsumption,
    NonExport,
    PeakShaving,
    GridSupportExport,
    GridSupportImport,
    FrequencyRegulation,
    RampRateControl,
    ReserveBackup,
    OutageSupply,
    ForcedCharge,
    ForcedDischarge,
    Fault,
}

impl BatteryOperationMode {
    /// The members in the order of the class (`for mode in BatteryOperationMode`).
    pub const ALL: [Self; 13] = [
        Self::Idle,
        Self::SelfConsumption,
        Self::NonExport,
        Self::PeakShaving,
        Self::GridSupportExport,
        Self::GridSupportImport,
        Self::FrequencyRegulation,
        Self::RampRateControl,
        Self::ReserveBackup,
        Self::OutageSupply,
        Self::ForcedCharge,
        Self::ForcedDischarge,
        Self::Fault,
    ];

    /// The value of the member (`str(mode)`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "IDLE",
            Self::SelfConsumption => "SELF_CONSUMPTION",
            Self::NonExport => "NON_EXPORT",
            Self::PeakShaving => "PEAK_SHAVING",
            Self::GridSupportExport => "GRID_SUPPORT_EXPORT",
            Self::GridSupportImport => "GRID_SUPPORT_IMPORT",
            Self::FrequencyRegulation => "FREQUENCY_REGULATION",
            Self::RampRateControl => "RAMP_RATE_CONTROL",
            Self::ReserveBackup => "RESERVE_BACKUP",
            Self::OutageSupply => "OUTAGE_SUPPLY",
            Self::ForcedCharge => "FORCED_CHARGE",
            Self::ForcedDischarge => "FORCED_DISCHARGE",
            Self::Fault => "FAULT",
        }
    }

    /// The member of a value, `None` for a text that is none.
    #[must_use]
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.as_str() == value)
    }
}

/// `class ApplianceOperationMode(StrEnum)`, its members in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "the members of the Python enum")]
pub enum ApplianceOperationMode {
    Off,
    Run,
    Defer,
    Pause,
    Resume,
    LimitPower,
    ForcedRun,
    Fault,
}

impl ApplianceOperationMode {
    /// The members in the order of the class.
    pub const ALL: [Self; 8] = [
        Self::Off,
        Self::Run,
        Self::Defer,
        Self::Pause,
        Self::Resume,
        Self::LimitPower,
        Self::ForcedRun,
        Self::Fault,
    ];

    /// The value of the member (`str(mode)`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Run => "RUN",
            Self::Defer => "DEFER",
            Self::Pause => "PAUSE",
            Self::Resume => "RESUME",
            Self::LimitPower => "LIMIT_POWER",
            Self::ForcedRun => "FORCED_RUN",
            Self::Fault => "FAULT",
        }
    }

    /// The member of a value, `None` for a text that is none.
    #[must_use]
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.as_str() == value)
    }
}
