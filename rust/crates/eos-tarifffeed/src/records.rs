//! The record classes: `FeedInTariffDataRecord` (`prediction/feedintariffabc.py`) and
//! `ElecFeeDataRecord` (`prediction/elecfeeabc.py`), as [`RecordClass`]es of `eos-data`.

use eos_data::record::RecordClass;
use eos_pydantic::schema::{Field, ModelBuilder, Type};
use eos_pydantic::value::{Dict, Value};

/// `Field(None, json_schema_extra={"description": text})`.
fn described(text: &str) -> Field {
    let mut field = Field::default(Value::None);
    field.json_schema_extra = Some(Value::Dict(Dict::from_str_pairs(vec![(
        "description".to_owned(),
        Value::Str(text.to_owned()),
    )])));
    field
}

fn optional_float() -> Type {
    Type::Optional(Box::new(Type::Float))
}

/// A computed field `<name>` of `self.<source> * 1000.0`, `None` for `None`.
fn per_kwh(builder: ModelBuilder, name: &str, source: &'static str, doc: &str) -> ModelBuilder {
    builder.computed_field(
        name,
        optional_float(),
        Some(doc),
        move |model| match model.get(source) {
            Some(Value::Float(f)) => Value::Float(f * 1000.0),
            _ => Value::None,
        },
    )
}

/// `FeedInTariffDataRecord` (`prediction/feedintariffabc.py`).
#[must_use]
pub fn feed_in_tariff_record() -> RecordClass {
    RecordClass::new("FeedInTariffDataRecord", None, &[], |builder| {
        let builder = builder
            .module("akkudoktoreos.prediction.feedintariffabc")
            .qualname("FeedInTariffDataRecord")
            .field(
                "feed_in_tariff_raw_wh",
                optional_float(),
                described("Raw feed in tariff per Wh, always excluding fees [amount/Wh]"),
            )
            .field(
                "feed_in_tariff_wh",
                optional_float(),
                described("Feed in tariff per Wh, including fees if configured [amount/Wh]"),
            );
        per_kwh(
            builder,
            "feed_in_tariff_kwh",
            "feed_in_tariff_wh",
            "Feed in tariff per kWh [amount/kWh].\n\nConvenience attribute calculated from \
             `feed_in_tariff_wh`.",
        )
    })
}

/// `ElecFeeDataRecord` (`prediction/elecfeeabc.py`).
#[must_use]
pub fn elec_fee_record() -> RecordClass {
    RecordClass::new("ElecFeeDataRecord", None, &[], |builder| {
        let builder = builder
            .module("akkudoktoreos.prediction.elecfeeabc")
            .qualname("ElecFeeDataRecord")
            .field(
                "elecfee_consumption_amt_wh",
                optional_float(),
                described(
                    "Total fixed fee for consumed energy per Wh [amount/Wh]. This is the \
                     accumulation of all fixed per-Wh fees payable on consumed energy - such \
                     as network charge, concession fee, and electricity charge - into a single \
                     amount.",
                ),
            )
            .field(
                "elecfee_consumption_percent_amt",
                optional_float(),
                described(
                    "Total fixed surcharge on consumed energy, given as a percentage of the \
                     monetary amount already charged for that energy [%]. This is the \
                     accumulation of all percentage-based surcharges payable on top of the \
                     consumed-energy fee - such as VAT - into a single percentage. This is a \
                     percentage of the fee amount, not a per-Wh rate.",
                ),
            )
            .field(
                "elecfee_feedin_amt_wh",
                optional_float(),
                described(
                    "Total fixed deduction from feed-in energy per Wh [amount/Wh]. This is the \
                     accumulation of all fixed per-Wh charges deducted from feed-in energy - \
                     such as metering fees or grid-operator handling charges - into a single \
                     amount. Applied after the percentage-based deduction, i.e. it reduces the \
                     price by a flat amount per Wh rather than by a share of the raw price.",
                ),
            )
            .field(
                "elecfee_feedin_percent_amt",
                optional_float(),
                described(
                    "Total percentage deducted from the raw feed-in price (spot price) [%]. \
                     This is the accumulation of all percentage-based deductions payable on \
                     the feed-in tariff - such as a marketing or balancing fee retained by the \
                     aggregator - into a single percentage. It is applied as `raw_price * (100 \
                     - percent) / 100`, i.e. it scales down the raw price rather than adding a \
                     surcharge to it.",
                ),
            );
        let builder = per_kwh(
            builder,
            "elecfee_consumption_amt_kwh",
            "elecfee_consumption_amt_wh",
            "Electricity fee for consumed energy per kWh [amount/kWh].\n\nThis is the \
             aggregation of fees that are to be paid by consumed energy per kWh - \"\nlike \
             network charge, concession fee, electricity charge.\"\n\nConvenience attribute \
             calculated from `elecfee_consumption_amt_wh`.",
        );
        per_kwh(
            builder,
            "elecfee_feedin_amt_kwh",
            "elecfee_feedin_amt_wh",
            "Electricity fee for feed-in energy per kWh [amount/kWh].\n\nThis is the \
             aggregation of fees that are to be paid by feed-in energy per kWh - \"\nlike \
             network charge, concession fee, electricity charge.\"\n\nConvenience attribute \
             calculated from `elecfee_feedin_amt_wh`.",
        )
    })
}
