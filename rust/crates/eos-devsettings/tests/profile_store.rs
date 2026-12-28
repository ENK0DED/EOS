//! The adapters of `eos-profile` (`profileadapter`): the store of `eos-profile` over the
//! profiles of the package reads as the settings' stores, and the errors keep their classes.
//!
//! No recorded case reads the real store (the targets hand the settings stub stores), so
//! these tests compare the adapters with `eos-profile` read directly.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eos_devsettings::profile::CurveFactory;
use eos_devsettings::profile::{BatteryProfileStore, InverterProfileStore, ProfileError};
use eos_devsettings::profileadapter::{
    EosProfileStore, PrecomputedCurveFactory, UNDEFINED_CLASS, profile_error,
};
use eos_profile::profilecurve::{CurveInterpolation, OutOfRangeBehavior, PrecomputedCurve};
use eos_profile::profilestore::{Compiled, DocumentType, ProfileStore};
use eos_pydantic::value::PyErrorValue;

fn package_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../src/akkudoktoreos")
        .canonicalize()
        .expect("the package of the checkout")
}

/// A store of the packaged profiles; the data folder holds no profile.
fn store() -> Arc<ProfileStore> {
    let data_folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("devsettings-no-profiles");
    Arc::new(ProfileStore::new(data_folder, package_root()))
}

const QUERIES: [f64; 9] = [-20.0, -0.5, 0.0, 0.1, 0.5, 1.0, 2.5, 45.0, f64::INFINITY];

#[test]
fn battery_profile_reads_as_compiled() {
    let store = store();
    let adapter = EosProfileStore::new(Arc::clone(&store));
    let profile = BatteryProfileStore::get(&adapter, "generic-lfp").expect("a packaged profile");
    let compiled = store
        .get(DocumentType::Battery, "generic-lfp", &[])
        .expect("a packaged profile");
    let Compiled::Battery(direct) = compiled.as_ref() else {
        panic!("a battery profile");
    };
    assert_eq!(profile.battery_model(), direct.battery_model);
    assert_eq!(profile.limit_unit(), direct.limit_unit);
    assert_eq!(profile.nominal_voltage_v(), direct.nominal_voltage_v);
    assert_eq!(profile.nominal_capacity_wh(), direct.nominal_capacity_wh);
    assert_eq!(profile.max_charge_power_w(), direct.max_charge_power_w);
    assert_eq!(
        profile.max_discharge_power_w(),
        direct.max_discharge_power_w
    );
    assert_eq!(
        profile.technical_min_soc_percent(),
        direct.technical_min_soc_percent
    );
    assert_eq!(
        profile.technical_max_soc_percent(),
        direct.technical_max_soc_percent
    );
    assert_eq!(
        profile.full_charge_interval_days(),
        direct.full_charge_interval_days
    );
    assert_eq!(
        profile.full_charge_detect_percentage(),
        direct.full_charge_detect_percentage
    );
    assert_eq!(
        profile.charge_efficiency().x(),
        direct.charge_efficiency.c_rate()
    );
    assert_eq!(
        profile.discharge_efficiency().y(),
        direct.discharge_efficiency.efficiency()
    );
    assert_eq!(
        profile.scale_efficiency_curves(),
        direct.scale_efficiency_curves
    );
    assert_eq!(
        profile.efficiency_reference_capacity_wh(),
        direct.efficiency_reference_capacity_wh
    );
    for query in QUERIES {
        assert_eq!(
            profile.charge_efficiency().lookup(query).ok(),
            direct.charge_efficiency.lookup(query).ok()
        );
        let scaled = profile
            .discharge_efficiency()
            .with_efficiency_at(query.abs(), 0.9)
            .map(|curve| curve.y().to_vec());
        let direct_scaled = direct
            .discharge_efficiency
            .0
            .with_efficiency_at(query.abs(), 0.9)
            .map(|curve| curve.y);
        assert_eq!(scaled.ok(), direct_scaled.ok());
        for soc in [0.0, 12.5, 50.0, 99.9, 100.0] {
            assert_eq!(
                profile.max_charge_crate(query, soc).ok(),
                direct.max_charge_crate(query, soc).ok()
            );
            assert_eq!(
                profile.max_discharge_crate(query, soc).ok(),
                direct.max_discharge_crate(query, soc).ok()
            );
        }
    }
}

#[test]
fn inverter_profile_reads_as_compiled() {
    let store = store();
    let adapter = EosProfileStore::new(Arc::clone(&store));
    let profile =
        InverterProfileStore::get(&adapter, "generic-hybrid").expect("a packaged profile");
    let compiled = store
        .get(DocumentType::Inverter, "generic-hybrid", &[])
        .expect("a packaged profile");
    let Compiled::Inverter(direct) = compiled.as_ref() else {
        panic!("an inverter profile");
    };
    assert_eq!(profile.inverter_model, direct.inverter_model);
    assert_eq!(profile.nominal_power_w, direct.nominal_power_w);
    assert_eq!(profile.max_ac_charge_power_w, direct.max_ac_charge_power_w);
    assert_eq!(
        profile.ac_charge_limits_total_charge,
        direct.ac_charge_limits_total_charge
    );
    assert_eq!(profile.standby_power_w, direct.standby_power_w);
    assert_eq!(
        profile.scale_efficiency_curves,
        direct.scale_efficiency_curves
    );
    assert_eq!(
        profile.dc_to_ac_efficiency.x(),
        direct.dc_to_ac_efficiency.x
    );
    assert_eq!(
        profile.ac_to_dc_efficiency.y(),
        direct.ac_to_dc_efficiency.y
    );
    assert_eq!(
        profile.power_derating.is_some(),
        direct.power_derating.is_some()
    );
    for query in QUERIES {
        let ours = |result: Result<f64, ProfileError>| result.map_err(|error| error.message);
        let theirs = |result: Result<f64, eos_profile::Error>| result.map_err(|e| e.to_string());
        assert_eq!(
            ours(profile.dc_to_ac_efficiency_at(query)),
            theirs(direct.dc_to_ac_efficiency_at(query))
        );
        assert_eq!(
            ours(profile.ac_to_dc_efficiency_at(query)),
            theirs(direct.ac_to_dc_efficiency_at(query))
        );
        assert_eq!(
            ours(profile.power_fraction_at(query)),
            theirs(direct.power_fraction_at(query))
        );
    }
}

#[test]
fn missing_profile_is_file_not_found() {
    let adapter = EosProfileStore::new(store());
    let Err(error) = BatteryProfileStore::get(&adapter, "no-such-profile") else {
        panic!("no profile of that name");
    };
    assert_eq!(error.class, "FileNotFoundError");
    assert!(error.is_os_error());
    let Err(error) = InverterProfileStore::get(&adapter, "no-such-profile") else {
        panic!("no profile of that name");
    };
    assert_eq!(error.class, "FileNotFoundError");
}

#[test]
fn factory_builds_linear_clamped_curves() {
    let curve = PrecomputedCurveFactory
        .curve_from_points(&[0.0, 1.0], &[0.9, 0.95])
        .expect("valid points");
    let direct = PrecomputedCurve::from_points(
        &[0.0, 1.0],
        &[0.9, 0.95],
        CurveInterpolation::Linear,
        OutOfRangeBehavior::ClampToNearest,
    )
    .expect("valid points");
    for query in [-1.0, 0.25, 2.0] {
        assert_eq!(
            curve.lookup(query).ok(),
            direct.lookup(query).ok(),
            "at {query}"
        );
    }
    let Err(error) = PrecomputedCurveFactory.curve_from_points(&[1.0, 0.0], &[0.9, 0.95]) else {
        panic!("decreasing breakpoints");
    };
    assert_eq!(
        (error.class.as_str(), error.message.as_str()),
        ("ValueError", "x breakpoints must be strictly increasing")
    );
}

#[test]
fn errors_keep_their_classes() {
    let raised = profile_error(eos_profile::Error::Model(
        eos_pydantic::model::Error::Raised(PyErrorValue {
            class: "UnicodeDecodeError".into(),
            message: "bad byte".into(),
        }),
    ));
    assert_eq!(raised.class, "UnicodeDecodeError");
    assert!(raised.is_value_error());
    let undefined = profile_error(eos_profile::Error::Undefined("no memory".into()));
    assert_eq!(undefined.class, UNDEFINED_CLASS);
    assert!(!undefined.is_os_or_value_error());
}
