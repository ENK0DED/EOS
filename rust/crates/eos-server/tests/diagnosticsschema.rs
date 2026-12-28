//! Every setting needs a decision on what a report of a failed run shows of it: this walks
//! the classes of the configuration as `tests/test_emsdiagnosticsschema.py` does.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};

use eos_coremodel::pyjson;
use eos_pydantic::{
    schema::{ModelField, Type},
    value::{Dict, Value},
};
use eos_server::secrets::is_secret_key;

/// `_REPORTED_CONFIG_FIELDS`: the fields a report shows, by class.
const REPORTED: &[(&str, &str)] = &[
    (
        "AdapterCommonSettings",
        "homeassistant mqtt nodered provider",
    ),
    (
        "AirDistributionSettings",
        "air_capacity_j_per_k air_temperature_bounds circulation_operation \
         default_fan_level_id fan_levels kind",
    ),
    (
        "AirFanLevel",
        "conductance_w_per_k electric_power_w electricity_included_in_cop level_id",
    ),
    (
        "BatteriesCommonSettings",
        "adapter_supports_discharge_limit adapter_supports_peak_shaving \
         adapter_supports_pv_charge_limit battery_profile capacity_estimation \
         charge_power_step_w charge_rates charge_start_datetime device_id discharge_rates \
         full_charge_allow_grid full_charge_completed_measurement_key full_charge_completion \
         full_charge_hold_hours full_charge_max_hold_hours full_charge_soc_percentage \
         grid_export_rates levelized_cost_of_storage_amt_kwh max_soc_percentage \
         min_charge_power_w min_soc_deadline_datetime min_soc_max_duration_h \
         min_soc_percentage profile_adjustment pv_charge_switchable reserve_mode \
         reserve_soc_percentage reserve_soc_time_windows soc_value_steps",
    ),
    (
        "BatteryCapacityEstimationSettings",
        "max_duration_hours measurement_boundary min_soc_change_percentage positive_power \
         power_key",
    ),
    (
        "BatteryProfileAdjustment",
        "charge_efficiency discharge_efficiency full_charge_detect_percentage \
         full_charge_interval_days max_charge_power_w max_discharge_power_w \
         nominal_capacity_wh",
    ),
    ("CacheCommonSettings", "cleanup_interval"),
    (
        "ConfigEOS",
        "adapter cache database devices elecfee elecprice ems eosdash feedintariff general \
         load logging measurement optimization prediction presence pvforecast server thermal \
         utils weather",
    ),
    ("CycleTimeWindowSequence", "windows"),
    (
        "DatabaseCommonSettings",
        "autosave_interval_sec batch_size compaction_interval_sec compression_level \
         initial_load_window_h keep_duration_h provider",
    ),
    (
        "DevicesCommonSettings",
        "batteries electric_vehicles grid_connection heat_sources home_appliances inverters \
         max_batteries max_electric_vehicles max_home_appliances max_inverters",
    ),
    ("DirectDistributionSettings", "kind"),
    (
        "DistributionTemperatureBounds",
        "max_temperature_c min_temperature_c",
    ),
    ("EOSdashCommonSettings", "plan"),
    (
        "EOSdashPlanSettings",
        "color energy_kwh factor_percent line_dash plan_table_open price_minor_unit style \
         visible width",
    ),
    (
        "ElecFeeCommonSettings",
        "elecfeefixed elecfeeimport provider",
    ),
    (
        "ElecFeeFixedCommonSettings",
        "consumption_amt_kwh consumption_percent_amt feedin_amt_kwh feedin_percent_amt",
    ),
    (
        "ElecPriceCommonSettings",
        "akkudoktor elecpricefixed elecpriceimport energycharts provider smard tibber",
    ),
    (
        "ElecPriceFixedCommonSettings",
        "elecprice_marketprice_amt_kwh",
    ),
    ("ElecPriceSMARDCommonSettings", "filter_id"),
    (
        "EnergyManagementCommonSettings",
        "interval mode startup_delay",
    ),
    (
        "FeedInTariffCommonSettings",
        "direct_marketing_enabled dvhubonline energycharts feedintarifffixed \
         feedintariffimport provider smard",
    ),
    ("FeedInTariffFixedCommonSettings", "feed_in_tariff_amt_kwh"),
    (
        "GeneralSettings",
        "config_save_interval_sec config_save_mode version",
    ),
    (
        "GridConnectionSettings",
        "export_limit_w import_limit_penalty_eur_per_kwh import_limit_w",
    ),
    (
        "HeatPumpCOPPoint",
        "cop delivery_temperature_c outdoor_temperature_c",
    ),
    (
        "HeatPumpCapacityPoint",
        "delivery_temperature_c outdoor_temperature_c thermal_power_w",
    ),
    (
        "HeatPumpConfiguration",
        "custom_profile defrost delivery_temperature_c delivery_temperature_measurement_key \
         electrical heating_curve preset source_temperature_c \
         source_temperature_measurement_key",
    ),
    (
        "HeatPumpDefrostSettings",
        "allow_unknown_cop_basis frost_energy_per_defrost_kwh frost_humidity_gate_full_percent \
         frost_humidity_gate_start_percent frost_rate_per_run_hour frost_zone_end_c \
         frost_zone_full_below_c mode",
    ),
    (
        "HeatPumpElectricalSettings",
        "extras_are_outside_cop running_auxiliary_power_w standby_power_w startup_energy_wh \
         startup_warmup_seconds",
    ),
    (
        "HeatPumpOperatingPoint",
        "delivery_temperature_c electric_power_w outdoor_temperature_c point_id quality_flags \
         thermal_power_w",
    ),
    (
        "HeatPumpProfile",
        "cop_includes_defrost cop_points heat_pump_type \
         maximum_operating_outdoor_temperature_c minimum_operating_outdoor_temperature_c \
         operating_point_interpolation operating_points profile_id provenance \
         thermal_max_points thermal_min_points",
    ),
    ("HeatPumpProvenance", "electric_power_basis quality"),
    (
        "HeatSourceSettings",
        "comfort_penalty_eur_per_kh device_id electric_power_measurement_key enabled heat_pump \
         idle_power_tolerance_w kind max_electric_power_w min_electric_power_w \
         protection_penalty_eur_per_kh shortfall_price_first_eur_per_kh \
         shortfall_price_second_eur_per_kh thermal_power_idle_electric_threshold_w \
         thermal_power_is_estimated thermal_power_measurement_key zone_ids",
    ),
    (
        "HomeApplianceCommonSettings",
        "consumption_wh cycle_time_windows cycles_completed_measurement_key deadline_datetime \
         deadline_policy device_id duration_h earliest_start_datetime \
         load_profile_interval_seconds load_profile_power_w min_cycle_gap_h num_cycles \
         run_started_measurement_key schedule_mode time_windows",
    ),
    ("HouseholdInput", "branch key polarity role"),
    ("HouseholdSettings", "inputs topology"),
    (
        "InverterCommonSettings",
        "battery_id dc_to_ac_efficiency_reference_load_fraction device_id inverter_profile \
         profile_adjustment",
    ),
    (
        "InverterProfileAdjustment",
        "ac_charge_limits_total_charge ac_to_dc_efficiency dc_to_ac_efficiency \
         dc_to_ac_efficiency_curve max_ac_charge_power_w max_power_w nominal_power_w",
    ),
    (
        "LoadAkkudoktorCommonSettings",
        "loadakkudoktor_year_energy_kwh",
    ),
    (
        "LoadCommonSettings",
        "loadakkudoktor loadimport provider vrm",
    ),
    (
        "LoggingCommonSettings",
        "api_level console_level file_level",
    ),
    (
        "MQTTAdapterCommonSettings",
        "device_ids homeassistant_discovery solution_keys",
    ),
    (
        "MeasurementChannelSettings",
        "integration_method interval_seconds max_gap_seconds quantity timestamp_reference unit",
    ),
    (
        "MeasurementCommonSettings",
        "channels emr_max_gap_seconds energy_context_seconds grid_export_emr_keys \
         grid_import_emr_keys historic_hours household load_emr_keys pv_production_emr_keys",
    ),
    (
        "OptimizationCommonSettings",
        "horizon_hours interval_sec measurement_max_age_seconds penalties search \
         self_consumption_interpolator tail_horizon_hours terminal_value_euro_per_kwh \
         terminal_value_mode terminal_value_window_hours",
    ),
    (
        "PVForecastAdaptiveAkkudoktorCommonSettings",
        "albedo apply_iam archive_retention_days backend calibration_azimuth_bin_degrees \
         calibration_days calibration_enabled calibration_max_factor calibration_min_factor \
         calibration_min_healthy_days calibration_outage_filter_enabled \
         calibration_outage_threshold calibration_prior_kwh calibration_reference_days \
         correction_mode diagnostics_days forecast_days inverter_efficiency learning_days \
         max_ac_power_w min_training_days min_validation_days min_validation_improvement \
         min_validation_samples nominal_total_peakpower_kw nowcast_enabled past_days \
         regional_horizon_hours regional_weather_model resolution_minutes \
         shift_to_interval_start snow_detection_ratio snow_enabled snow_feedback_enabled \
         snow_feedback_gain snow_feedback_memory_hours snow_feedback_min_fraction \
         snow_lookback_days snow_threshold_depth_cm snow_threshold_snowfall_cm_per_hour \
         solar_response_enabled temperature_coefficient total_curtailment_key \
         total_curtailment_sensitive total_learning_guard_key total_learning_guard_max \
         total_learning_guard_max_gap_seconds total_measurement_key training_delay_minutes \
         transposition_model trend_enabled validation_days weather_models \
         weather_response_enabled",
    ),
    (
        "PVForecastAkkudoktorLocalCommonSettings",
        "albedo apply_iam backend calibration_azimuth_bin_degrees calibration_days \
         calibration_enabled calibration_max_factor calibration_min_factor \
         calibration_min_healthy_days calibration_outage_filter_enabled \
         calibration_outage_threshold calibration_prior_kwh calibration_reference_days \
         forecast_days inverter_efficiency past_days resolution_minutes \
         shift_to_interval_start snow_detection_ratio snow_enabled snow_feedback_enabled \
         snow_feedback_gain snow_feedback_memory_hours snow_feedback_min_fraction \
         snow_lookback_days snow_threshold_depth_cm snow_threshold_snowfall_cm_per_hour \
         temperature_coefficient transposition_model weather_models",
    ),
    (
        "PVForecastCommonSettings",
        "adaptive akkudoktor forecastsolar homeassistant max_planes planes provider \
         pvforecastimport pvlib pvnode solcast vrm",
    ),
    (
        "PVForecastHomeAssistantCommonSettings",
        "attribute datetime_key value_key value_unit",
    ),
    ("PVForecastPVNodeCommonSettings", "forecast_days"),
    (
        "PVForecastPlaneSetting",
        "albedo correction_group curtailment_key curtailment_sensitive inverter_model \
         inverter_paco learning_guard_key learning_guard_max learning_guard_max_gap_seconds \
         loss measurement_key module_model modules_per_string mountingplace nowcast_reference \
         optimal_surface_tilt optimalangles parameters_estimated peakpower pvtechchoice \
         strings_per_inverter surface_azimuth surface_tilt trackingtype",
    ),
    ("PredictionCommonSettings", "historic_hours hours"),
    (
        "PresenceCommonSettings",
        "absence_delay_seconds absence_probability_threshold absence_return_hold_minutes \
         allow_provisional_setback history_days local_correction_seconds \
         minimum_bucket_coverage minimum_support_days occupancy_hold_seconds provider \
         recency_half_life_days sample_max_age_seconds zones",
    ),
    ("PresenceZoneSettings", "ignore_windows measurement_key"),
    ("SearchCommonSettings", "effort time_budget_seconds"),
    (
        "ServerCommonSettings",
        "eosdash_supervise_interval_sec mdns_enabled reload startup_eosdash verbose",
    ),
    (
        "ThermalBuildingRC2Parameters",
        "heat_gain_kelvin_per_kwh mass_capacity_ratio room_loss_per_hour \
         room_mass_exchange_per_hour",
    ),
    (
        "ThermalComfortBand",
        "max_temperature_c min_temperature_c target_temperature_c",
    ),
    (
        "ThermalCommonSettings",
        "absence_delay_seconds electric_power_block_seconds measurement_max_age_seconds mode \
         pattern_polish_seconds plan_ttl_seconds planning_time_limit_seconds \
         presence_max_age_seconds solver_process_grace_seconds solver_process_memory_limit_mb \
         tracking zones",
    ),
    (
        "ThermalDistributionMeasurementBindings",
        "air_temperature_measurement_key buffer_temperature_measurement_key \
         emitter_temperature_measurement_key water_temperature_measurement_key",
    ),
    (
        "ThermalDistributionObserverSettings",
        "maximum_emitter_uncertainty_c maximum_steps",
    ),
    (
        "ThermalRC2Parameters",
        "electric_gain_kelvin_per_kwh mass_capacity_ratio room_loss_per_hour \
         room_mass_exchange_per_hour",
    ),
    (
        "ThermalTrackingSettings",
        "absence_delay_seconds cold_guard_below_manual_c enabled lease_seconds max_decrease_c \
         max_increase_c maximum_preheat_temperature_c measured_room_ceiling_above_manual_c \
         minimum_temperature_c occupied_tolerance_c operation operator_max_age_seconds \
         presence_max_age_seconds room_max_age_seconds source_max_age_seconds zone_id",
    ),
    (
        "ThermalZoneSettings",
        "absence_minimum_temperature_c allow_warm_coasting comfort distribution \
         distribution_measurements distribution_observer enabled minimum_state_history_hours \
         model_parameters model_reference outdoor_temperature_measurement_key presence_area_id \
         presence_measurement_key recovery_max_heating_rate_kelvin_per_hour \
         room_temperature_measurement_key state_history_hours \
         state_room_observation_window_seconds target_max_age_seconds target_measurement_key \
         unoccupied_comfort zone_id",
    ),
    (
        "TimeWindow",
        "date day_of_week duration end_time month start_time",
    ),
    ("TimeWindowSequence", "windows"),
    (
        "ValueTimeWindow",
        "date day_of_week duration end_time month start_time value",
    ),
    ("ValueTimeWindowSequence", "windows"),
    (
        "WaterBufferSettings",
        "capacity_j_per_k fluid_specific_heat_j_per_kg_k temperature_bounds \
         transfer_conductance_w_per_k transfer_mass_flow_kg_per_s",
    ),
    (
        "WaterDistributionSettings",
        "buffer circulation_operation emitter_capacity_j_per_k emitter_temperature_bounds \
         emitter_to_room_conductance_w_per_k emitter_type fluid_specific_heat_j_per_kg_k kind \
         pump_electric_power_w pump_electricity_included_in_cop source_mass_flow_kg_per_s \
         water_capacity_j_per_k water_temperature_bounds water_to_emitter_conductance_w_per_k",
    ),
    (
        "WaterHeatingCurve",
        "design_outdoor_temperature_c heating_limit_outdoor_temperature_c \
         max_flow_temperature_c min_flow_temperature_c reference_room_temperature_c \
         room_target_correction_gain",
    ),
    ("WeatherCommonSettings", "provider weatherimport"),
];

/// The same for the fields that only this fork has: they say nothing about the installation.
const REPORTED_HERE: &[(&str, &str)] = &[(
    "PredictionCommonSettings",
    "keep_price_history price_lookback_days weather_fallback_providers weather_max_age_hours",
)];

/// `_MASKED_CONFIG_PATHS`: the secrets, of which a report shows `***`.
const MASKED: &[&str] = &[
    "adapter.homeassistant.token",
    "adapter.mqtt.password",
    "elecprice.tibber.access_token",
    "load.vrm.token",
    "pvforecast.forecastsolar.api_key",
    "pvforecast.homeassistant.token",
    "pvforecast.pvnode.api_key",
    "pvforecast.solcast.api_key",
    "pvforecast.vrm.token",
];

/// The class and the declaration of each field by its path, `*` for an item.
type Fields<'a> = BTreeMap<String, Vec<(&'a str, &'a ModelField)>>;

/// `_config_fields`.
fn walk<'a>(annotation: &'a Type, prefix: &str, fields: &mut Fields<'a>) {
    let items = format!("{prefix}.*");
    match annotation {
        Type::Optional(of) | Type::Annotated(of, _) => walk(of, prefix, fields),
        Type::Union(members) => members.iter().for_each(|of| walk(of, prefix, fields)),
        Type::Tuple(members) => members.iter().for_each(|of| walk(of, &items, fields)),
        Type::List(of)
        | Type::TupleOf(of)
        | Type::Set(of)
        | Type::FrozenSet(of)
        | Type::Dict(_, of) => walk(of, &items, fields),
        Type::TypeVar(var) => {
            if let Some(bound) = &var.bound {
                walk(bound, prefix, fields);
            }
        }
        Type::Model(class) => {
            for field in &class.fields {
                let path = match prefix {
                    "" => field.name.clone(),
                    _ => format!("{prefix}.{}", field.name),
                };
                let found = fields.entry(path.clone()).or_default();
                found.push((&class.name, field));
                walk(&field.annotation, &path, fields);
            }
        }
        _ => {}
    }
}

/// `_exclude_paths`.
fn excluded(exclude: &Value, prefix: &str, paths: &mut BTreeSet<String>) {
    let Value::Dict(exclude) = exclude else {
        panic!("{prefix} is neither excluded nor a group");
    };
    for (name, child) in exclude.iter() {
        let name = name.str();
        let path = format!("{prefix}{}", if name == "__all__" { "*" } else { &name });
        if matches!(child, Value::Bool(true)) {
            paths.insert(path);
        } else {
            excluded(child, &format!("{path}."), paths);
        }
    }
}

fn is_text(annotation: &Type) -> bool {
    match annotation {
        Type::Str => true,
        Type::Optional(of) => matches!(**of, Type::Str),
        _ => false,
    }
}

#[test]
fn every_setting_has_a_decision_on_its_privacy() {
    let world = support::World::new("report-schema");
    let environ = ["EOS_DIR", "EOS_CONFIG_DIR"].map(|key| (key.to_owned(), world.text.clone()));
    let config = world
        .config(environ.into(), Dict::new(), &Dict::new())
        .unwrap();
    let root = Type::Model(config.classes().config_eos.model.clone());
    let mut fields = Fields::new();
    walk(&root, "", &mut fields);

    let mut private = BTreeSet::new();
    let exclude = pyjson::loads(include_str!("../../eos-diagnostics/src/private.json")).unwrap();
    excluded(&exclude, "", &mut private);
    let stale: Vec<_> = private
        .iter()
        .filter(|p| !fields.contains_key(*p))
        .collect();

    let mut omitted = private.clone();
    omitted.extend(
        fields
            .iter()
            .filter(|(_, found)| found.iter().any(|(_, field)| field.field.exclude))
            .map(|(path, _)| path.clone()),
    );
    let left_out = |path: &str| {
        omitted.contains(path)
            || path
                .match_indices('.')
                .any(|(n, _)| omitted.contains(&path[..n]))
    };
    let (mut masked, mut reported) = (BTreeSet::new(), BTreeSet::new());
    for (path, found) in fields.iter().filter(|(path, _)| !left_out(path)) {
        let name = path.rsplit('.').next().unwrap();
        if is_secret_key(name) {
            masked.insert(path.as_str());
            // Only a text is masked, a collection is walked.
            for (_, field) in found {
                assert!(is_text(&field.annotation), "{path} is a secret but no text");
            }
        } else {
            reported.extend(found.iter().map(|(class, _)| (*class, name)));
        }
    }
    let decided: BTreeSet<_> = [REPORTED, REPORTED_HERE]
        .concat()
        .into_iter()
        .flat_map(|(class, names)| names.split(' ').map(move |name| (class, name)))
        .collect();
    let new: Vec<_> = reported.difference(&decided).collect();
    let gone: Vec<_> = decided.difference(&reported).collect();
    assert!(
        new.is_empty() && gone.is_empty() && stale.is_empty(),
        "Decide for each new setting whether a report may show it: add it here, or to \
         private.json of eos-diagnostics.\nnew: {new:?}\ngone: {gone:?}\nexcluded but no \
         setting: {stale:?}"
    );
    assert_eq!(masked, MASKED.iter().copied().collect());
}
