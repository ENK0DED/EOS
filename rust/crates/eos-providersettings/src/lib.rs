//! The settings models of the forecast providers, measurements and adapters of
//! Akkudoktor-EOS (`SettingsBaseModel` classes of `akkudoktoreos/prediction`,
//! `akkudoktoreos/measurement` and `akkudoktoreos/adapter`), declared on `eos-pydantic`.
//!
//! Only the models are ported, with the enums, constants and functions their types,
//! defaults, validators and computed fields use; the providers, containers and adapters
//! of the same files are other packages. One Rust module per Python module; each model is
//! a function that returns its class, built from the classes of its nested models.
//! [`Classes::new`] builds all of them once, so that a nested class is the same `Arc`
//! wherever it is used (`eos-pydantic` compares model classes by identity).
//!
//! What a model reads from elsewhere (the provider ids of the provider classes, ...) comes
//! through the traits of [`seams`], each marked with the package that implements it.
//!
//! Golden cases: `parity/golden/providersettings`, recorded by
//! `parity/targets/providersettings.py`. `rust/PORTING.md` (section
//! `eos-providersettings`) has the rules.

pub mod adapter;
pub mod base;
pub mod measurement;
pub mod prediction;
pub mod seams;

use std::sync::Arc;

use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::EnumClass;

use crate::adapter::{homeassistant, nodered};
use crate::measurement::{batterycapacity, household};
use crate::prediction::{
    elecfee, elecfeefixed, elecfeeimport, elecprice, elecpriceakkudoktor, elecpriceenergycharts,
    elecpricefixed, elecpriceimport, elecpricesmard, elecpricetibber, feedintariff,
    feedintariffakkudoktor, feedintariffdvhubonline, feedintariffenergycharts, feedintarifffixed,
    feedintariffimport, feedintariffsmard, feedintarifftibber, load, loadakkudoktor, loadimport,
    loadvrm, presence, pvakkuadapt, pvforecast, pvforecastakkudoktorlocal, pvforecastforecastsolar,
    pvforecasthomeassistant, pvforecastimport, pvforecastpvlib, pvforecastpvnode,
    pvforecastsolcast, pvforecastvrm, weather, weatherimport,
};
use crate::seams::Seams;

/// The fields whose types or validators hold dates, times, durations or time windows,
/// which wait for
/// `eos-pydantic-time` and the time window models of `eos-commonsettings`: (model, field).
/// Their models are declared without them (`// DATE FIELDS WAITING` at each place).
pub const DATE_FIELDS_WAITING: &[(&str, &str)] = &[
    (
        "ElecPriceFixedCommonSettings",
        "elecprice_marketprice_amt_kwh",
    ),
    ("ElecFeeFixedCommonSettings", "consumption_amt_kwh"),
    ("ElecFeeFixedCommonSettings", "consumption_percent_amt"),
    ("ElecFeeFixedCommonSettings", "feedin_amt_kwh"),
    ("ElecFeeFixedCommonSettings", "feedin_percent_amt"),
    ("FeedInTariffFixedCommonSettings", "feed_in_tariff_amt_kwh"),
    ("PresenceZoneSettings", "ignore_windows"),
    ("PresenceAbsence", "start"),
    ("PresenceAbsence", "end"),
];

/// The models that leave out a required field of [`DATE_FIELDS_WAITING`]: no input
/// validates as in the reference (`PresenceAbsence.start`).
pub const DATE_MODELS_WAITING: &[&str] = &["PresenceAbsence"];

/// Every class of this crate, each built once.
pub struct Classes {
    /// `prediction/elecpriceenergycharts.py:EnergyChartsBiddingZones`.
    pub energy_charts_bidding_zones: Arc<EnumClass>,
    /// Every model class, in the order of the Python modules.
    pub models: Vec<Arc<ModelClass>>,
}

impl Classes {
    /// Builds every class, with the seams the validators and computed fields ask.
    #[must_use]
    pub fn new(seams: &Seams) -> Self {
        let provider_ids = &seams.prediction_provider_ids;
        let zones = elecpriceenergycharts::energy_charts_bidding_zones();

        // Electricity price.
        let price_akkudoktor = elecpriceakkudoktor::elec_price_akkudoktor_common_settings();
        let price_energycharts =
            elecpriceenergycharts::elec_price_energy_charts_common_settings(&zones);
        let price_fixed = elecpricefixed::elec_price_fixed_common_settings();
        let price_import = elecpriceimport::elec_price_import_common_settings();
        let price_smard = elecpricesmard::elec_price_smard_common_settings();
        let price_tibber = elecpricetibber::elec_price_tibber_common_settings();
        let price = elecprice::elec_price_common_settings(
            provider_ids,
            &elecprice::Nested {
                akkudoktor: &price_akkudoktor,
                elecpricefixed: &price_fixed,
                elecpriceimport: &price_import,
                energycharts: &price_energycharts,
                smard: &price_smard,
                tibber: &price_tibber,
            },
        );

        // Electricity fees.
        let fee_fixed = elecfeefixed::elec_fee_fixed_common_settings();
        let fee_import = elecfeeimport::elec_fee_import_common_settings();
        let fee = elecfee::elec_fee_common_settings(provider_ids, &fee_fixed, &fee_import);

        // Feed-in tariff.
        let feedin_akkudoktor = feedintariffakkudoktor::feed_in_tariff_akkudoktor_common_settings();
        let feedin_dvhub = feedintariffdvhubonline::feed_in_tariff_dvhub_online_common_settings();
        let feedin_energycharts =
            feedintariffenergycharts::feed_in_tariff_energy_charts_common_settings(&zones);
        let feedin_fixed = feedintarifffixed::feed_in_tariff_fixed_common_settings();
        let feedin_import = feedintariffimport::feed_in_tariff_import_common_settings();
        let feedin_smard = feedintariffsmard::feed_in_tariff_smard_common_settings();
        let feedin_tibber = feedintarifftibber::feed_in_tariff_tibber_common_settings();
        let feedin = feedintariff::feed_in_tariff_common_settings(
            provider_ids,
            &feedintariff::Nested {
                feedintarifffixed: &feedin_fixed,
                feedintariffimport: &feedin_import,
                dvhubonline: &feedin_dvhub,
                energycharts: &feedin_energycharts,
                smard: &feedin_smard,
            },
        );

        // Load.
        let load_akkudoktor = loadakkudoktor::load_akkudoktor_common_settings();
        let load_import = loadimport::load_import_common_settings();
        let load_vrm = loadvrm::load_vrm_common_settings();
        let load = load::load_common_settings(
            provider_ids,
            &load::Nested {
                loadakkudoktor: &load_akkudoktor,
                loadimport: &load_import,
                vrm: &load_vrm,
            },
        );

        // Weather.
        let weather_import = weatherimport::weather_import_common_settings();
        let weather = weather::weather_common_settings(provider_ids, &weather_import);

        // PV forecast.
        let pv_local = pvforecastakkudoktorlocal::pv_forecast_akkudoktor_local_common_settings();
        let pv_adaptive = pvakkuadapt::pv_forecast_adaptive_akkudoktor_common_settings(&pv_local);
        let pv_forecastsolar =
            pvforecastforecastsolar::pv_forecast_forecast_solar_common_settings();
        let pv_homeassistant =
            pvforecasthomeassistant::pv_forecast_home_assistant_common_settings();
        let pv_import = pvforecastimport::pv_forecast_import_common_settings();
        let pv_pvlib = pvforecastpvlib::pv_forecast_pv_lib_common_settings();
        let pv_pvnode = pvforecastpvnode::pv_forecast_pv_node_common_settings();
        let pv_solcast = pvforecastsolcast::pv_forecast_solcast_common_settings();
        let pv_vrm = pvforecastvrm::pv_forecast_vrm_common_settings();
        let pv_plane = pvforecast::pv_forecast_plane_setting();
        let pv = pvforecast::pv_forecast_common_settings(
            provider_ids,
            &pvforecast::Nested {
                akkudoktor: &pv_local,
                adaptive: &pv_adaptive,
                pvforecastimport: &pv_import,
                vrm: &pv_vrm,
                homeassistant: &pv_homeassistant,
                pvlib: &pv_pvlib,
                pvnode: &pv_pvnode,
                forecastsolar: &pv_forecastsolar,
                solcast: &pv_solcast,
                plane: &pv_plane,
            },
        );

        // General prediction and presence.
        let prediction = prediction::prediction::prediction_common_settings();
        let presence_zone = presence::presence_zone_settings();
        let presence_absence = presence::presence_absence();
        let presence = presence::presence_common_settings(&presence_zone, &presence_absence);

        // Measurements.
        let household_input = household::household_input();
        let household = household::household_settings(&household_input);
        let channel = measurement::measurement::measurement_channel_settings();
        let measurement = measurement::measurement::measurement_common_settings(
            &channel,
            &household,
            &seams.record_attributes,
        );
        let battery_capacity = batterycapacity::battery_capacity_estimation_settings();

        // Adapters.
        let adapter_homeassistant =
            homeassistant::home_assistant_adapter_common_settings(&seams.homeassistant);
        let adapter_nodered = nodered::node_red_adapter_common_settings(&seams.host_resolver);
        let adapter = adapter::adapter::adapter_common_settings(
            &seams.adapter_provider_ids,
            &adapter_homeassistant,
            &adapter_nodered,
        );

        let models = vec![
            price_akkudoktor,
            price_energycharts,
            price_fixed,
            price_import,
            price_smard,
            price_tibber,
            price,
            fee_fixed,
            fee_import,
            fee,
            feedin_akkudoktor,
            feedin_dvhub,
            feedin_energycharts,
            feedin_fixed,
            feedin_import,
            feedin_smard,
            feedin_tibber,
            feedin,
            load_akkudoktor,
            load_import,
            load_vrm,
            load,
            weather_import,
            weather,
            pv_local,
            pv_adaptive,
            pv_forecastsolar,
            pv_homeassistant,
            pv_import,
            pv_pvlib,
            pv_pvnode,
            pv_solcast,
            pv_vrm,
            pv_plane,
            pv,
            prediction,
            presence_zone,
            presence_absence,
            presence,
            household_input,
            household,
            channel,
            measurement,
            battery_capacity,
            adapter_homeassistant,
            adapter_nodered,
            adapter,
        ];
        Self {
            energy_charts_bidding_zones: zones,
            models,
        }
    }

    /// The model class of the given name.
    #[must_use]
    pub fn model(&self, name: &str) -> Option<&Arc<ModelClass>> {
        self.models.iter().find(|class| class.name == name)
    }
}
