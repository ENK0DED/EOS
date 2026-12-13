//! The ten `StrEnum` classes of `core/emplan.py`, in definition order.

use std::sync::{Arc, OnceLock};

use eos_coremodel::hint;
use eos_pydantic::value::{EnumClass, EnumKind, Value};

use super::MODULE;

/// A `StrEnum` of the module with its members `(name, value)`, registered with the module
/// for the hints of `eos-coremodel`.
//
// WAITING: eos-pydantic: the module of an enum class (`EnumClass` has none; `eos-coremodel`
// keeps it by `register_enum`).
fn str_enum(name: &str, members: &[(&str, &str)]) -> Arc<EnumClass> {
    let class = EnumClass::new(
        name,
        EnumKind::StrEnum,
        members
            .iter()
            .map(|(member, value)| (*member, Value::from(*value)))
            .collect(),
    );
    hint::register_enum(&class, MODULE);
    class
}

/// `core/emplan.py:RoleType`: Enumeration of energy resource roles in the system.
#[must_use]
pub fn role_type() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "RoleType",
            &[
                ("ENERGY_PRODUCER", "ENERGY_PRODUCER"),
                ("ENERGY_CONSUMER", "ENERGY_CONSUMER"),
                ("ENERGY_STORAGE", "ENERGY_STORAGE"),
            ],
        )
    })
}

/// `core/emplan.py:Commodity`: Enumeration of energy commodities supported in the system.
#[must_use]
pub fn commodity() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "Commodity",
            &[
                ("GAS", "GAS"),
                ("HEAT", "HEAT"),
                ("ELECTRICITY", "ELECTRICITY"),
                ("OIL", "OIL"),
            ],
        )
    })
}

/// `core/emplan.py:CommodityQuantity`: Enumeration of specific commodity quantities and measurement types.
#[must_use]
pub fn commodity_quantity() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "CommodityQuantity",
            &[
                ("ELECTRIC_POWER_L1", "ELECTRIC.POWER.L1"),
                ("ELECTRIC_POWER_L2", "ELECTRIC.POWER.L2"),
                ("ELECTRIC_POWER_L3", "ELECTRIC.POWER.L3"),
                ("ELECTRIC_POWER_3_PHASE_SYM", "ELECTRIC.POWER.3_PHASE_SYM"),
                ("NATURAL_GAS_FLOW_RATE", "NATURAL_GAS.FLOW_RATE"),
                ("HYDROGEN_FLOW_RATE", "HYDROGEN.FLOW_RATE"),
                ("HEAT_TEMPERATURE", "HEAT.TEMPERATURE"),
                ("HEAT_FLOW_RATE", "HEAT.FLOW_RATE"),
                ("HEAT_THERMAL_POWER", "HEAT.THERMAL_POWER"),
                ("OIL_FLOW_RATE", "OIL.FLOW_RATE"),
                ("CURRENCY", "CURRENCY"),
            ],
        )
    })
}

/// `core/emplan.py:Currency`: Enumeration of currency codes following ISO 4217 standard.
#[must_use]
pub fn currency() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "Currency",
            &[
                ("AED", "AED"),
                ("AFN", "AFN"),
                ("ALL", "ALL"),
                ("AMD", "AMD"),
                ("ANG", "ANG"),
                ("AOA", "AOA"),
                ("ARS", "ARS"),
                ("AUD", "AUD"),
                ("AWG", "AWG"),
                ("AZN", "AZN"),
                ("BAM", "BAM"),
                ("BBD", "BBD"),
                ("BDT", "BDT"),
                ("BGN", "BGN"),
                ("BHD", "BHD"),
                ("BIF", "BIF"),
                ("BMD", "BMD"),
                ("BND", "BND"),
                ("BOB", "BOB"),
                ("BRL", "BRL"),
                ("BSD", "BSD"),
                ("BTN", "BTN"),
                ("BWP", "BWP"),
                ("BYN", "BYN"),
                ("BZD", "BZD"),
                ("CAD", "CAD"),
                ("CDF", "CDF"),
                ("CHF", "CHF"),
                ("CLP", "CLP"),
                ("CNY", "CNY"),
                ("COP", "COP"),
                ("CRC", "CRC"),
                ("CUP", "CUP"),
                ("CVE", "CVE"),
                ("CZK", "CZK"),
                ("DJF", "DJF"),
                ("DKK", "DKK"),
                ("DOP", "DOP"),
                ("DZD", "DZD"),
                ("EGP", "EGP"),
                ("ERN", "ERN"),
                ("ETB", "ETB"),
                ("EUR", "EUR"),
                ("FJD", "FJD"),
                ("FKP", "FKP"),
                ("FOK", "FOK"),
                ("GBP", "GBP"),
                ("GEL", "GEL"),
                ("GGP", "GGP"),
                ("GHS", "GHS"),
                ("GIP", "GIP"),
                ("GMD", "GMD"),
                ("GNF", "GNF"),
                ("GTQ", "GTQ"),
                ("GYD", "GYD"),
                ("HKD", "HKD"),
                ("HNL", "HNL"),
                ("HRK", "HRK"),
                ("HTG", "HTG"),
                ("HUF", "HUF"),
                ("IDR", "IDR"),
                ("ILS", "ILS"),
                ("IMP", "IMP"),
                ("INR", "INR"),
                ("IQD", "IQD"),
                ("IRR", "IRR"),
                ("ISK", "ISK"),
                ("JEP", "JEP"),
                ("JMD", "JMD"),
                ("JOD", "JOD"),
                ("JPY", "JPY"),
                ("KES", "KES"),
                ("KGS", "KGS"),
                ("KHR", "KHR"),
                ("KID", "KID"),
                ("KMF", "KMF"),
                ("KRW", "KRW"),
                ("KWD", "KWD"),
                ("KYD", "KYD"),
                ("KZT", "KZT"),
                ("LAK", "LAK"),
                ("LBP", "LBP"),
                ("LKR", "LKR"),
                ("LRD", "LRD"),
                ("LSL", "LSL"),
                ("LYD", "LYD"),
                ("MAD", "MAD"),
                ("MDL", "MDL"),
                ("MGA", "MGA"),
                ("MKD", "MKD"),
                ("MMK", "MMK"),
                ("MNT", "MNT"),
                ("MOP", "MOP"),
                ("MRU", "MRU"),
                ("MUR", "MUR"),
                ("MVR", "MVR"),
                ("MWK", "MWK"),
                ("MXN", "MXN"),
                ("MYR", "MYR"),
                ("MZN", "MZN"),
                ("NAD", "NAD"),
                ("NGN", "NGN"),
                ("NIO", "NIO"),
                ("NOK", "NOK"),
                ("NPR", "NPR"),
                ("NZD", "NZD"),
                ("OMR", "OMR"),
                ("PAB", "PAB"),
                ("PEN", "PEN"),
                ("PGK", "PGK"),
                ("PHP", "PHP"),
                ("PKR", "PKR"),
                ("PLN", "PLN"),
                ("PYG", "PYG"),
                ("QAR", "QAR"),
                ("RON", "RON"),
                ("RSD", "RSD"),
                ("RUB", "RUB"),
                ("RWF", "RWF"),
                ("SAR", "SAR"),
                ("SBD", "SBD"),
                ("SCR", "SCR"),
                ("SDG", "SDG"),
                ("SEK", "SEK"),
                ("SGD", "SGD"),
                ("SHP", "SHP"),
                ("SLE", "SLE"),
                ("SLL", "SLL"),
                ("SOS", "SOS"),
                ("SRD", "SRD"),
                ("SSP", "SSP"),
                ("STN", "STN"),
                ("SYP", "SYP"),
                ("SZL", "SZL"),
                ("THB", "THB"),
                ("TJS", "TJS"),
                ("TMT", "TMT"),
                ("TND", "TND"),
                ("TOP", "TOP"),
                ("TRY", "TRY"),
                ("TTD", "TTD"),
                ("TVD", "TVD"),
                ("TWD", "TWD"),
                ("TZS", "TZS"),
                ("UAH", "UAH"),
                ("UGX", "UGX"),
                ("USD", "USD"),
                ("UYU", "UYU"),
                ("UZS", "UZS"),
                ("VES", "VES"),
                ("VND", "VND"),
                ("VUV", "VUV"),
                ("WST", "WST"),
                ("XAF", "XAF"),
                ("XCD", "XCD"),
                ("XOF", "XOF"),
                ("XPF", "XPF"),
                ("YER", "YER"),
                ("ZAR", "ZAR"),
                ("ZMW", "ZMW"),
                ("ZWL", "ZWL"),
            ],
        )
    })
}

/// `core/emplan.py:InstructionStatus`: Enumeration of possible instruction status values.
#[must_use]
pub fn instruction_status() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "InstructionStatus",
            &[
                ("NEW", "NEW"),
                ("ACCEPTED", "ACCEPTED"),
                ("REJECTED", "REJECTED"),
                ("REVOKED", "REVOKED"),
                ("STARTED", "STARTED"),
                ("SUCCEEDED", "SUCCEEDED"),
                ("ABORTED", "ABORTED"),
            ],
        )
    })
}

/// `core/emplan.py:ControlType`: Enumeration of different control types supported by the system.
#[must_use]
pub fn control_type() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "ControlType",
            &[
                (
                    "POWER_ENVELOPE_BASED_CONTROL",
                    "POWER_ENVELOPE_BASED_CONTROL",
                ),
                ("POWER_PROFILE_BASED_CONTROL", "POWER_PROFILE_BASED_CONTROL"),
                (
                    "OPERATION_MODE_BASED_CONTROL",
                    "OPERATION_MODE_BASED_CONTROL",
                ),
                ("FILL_RATE_BASED_CONTROL", "FILL_RATE_BASED_CONTROL"),
                ("DEMAND_DRIVEN_BASED_CONTROL", "DEMAND_DRIVEN_BASED_CONTROL"),
                ("NOT_CONTROLABLE", "NOT_CONTROLABLE"),
                ("NO_SELECTION", "NO_SELECTION"),
            ],
        )
    })
}

/// `core/emplan.py:PEBCPowerEnvelopeLimitType`: Enumeration of power envelope limit types for Power Envelope Based Control.
#[must_use]
pub fn pebc_power_envelope_limit_type() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "PEBCPowerEnvelopeLimitType",
            &[
                ("UPPER_LIMIT", "UPPER_LIMIT"),
                ("LOWER_LIMIT", "LOWER_LIMIT"),
            ],
        )
    })
}

/// `core/emplan.py:PEBCPowerEnvelopeConsequenceType`: Enumeration of consequences when power is limited for Power Envelope Based Control.
#[must_use]
pub fn pebc_power_envelope_consequence_type() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "PEBCPowerEnvelopeConsequenceType",
            &[("VANISH", "VANISH"), ("DEFER", "DEFER")],
        )
    })
}

/// `core/emplan.py:ReceptionStatusValues`: Enumeration of status values for data reception.
#[must_use]
pub fn reception_status_values() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "ReceptionStatusValues",
            &[("SUCCEEDED", "SUCCEEDED"), ("REJECTED", "REJECTED")],
        )
    })
}

/// `core/emplan.py:PPBCPowerSequenceStatus`: Enumeration of status values for Power Profile Based Control sequences.
#[must_use]
pub fn ppbc_power_sequence_status() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        str_enum(
            "PPBCPowerSequenceStatus",
            &[
                ("NOT_SCHEDULED", "NOT_SCHEDULED"),
                ("SCHEDULED", "SCHEDULED"),
                ("EXECUTING", "EXECUTING"),
                ("INTERRUPTED", "INTERRUPTED"),
                ("FINISHED", "FINISHED"),
                ("ABORTED", "ABORTED"),
            ],
        )
    })
}
