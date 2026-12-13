//! Replays the golden cases of `parity/targets/devsettingsformer.py`: the compatibility with
//! the device settings from before device profiles (`formersettings.rs`).

mod common;

use std::sync::{Arc, OnceLock};

use common::golden::plain;
use common::{Registry, decode, encode};
use eos_devsettings::batterysettings::batteries_common_settings;
use eos_devsettings::formersettings::{
    CurrentDevices, FORMER_GROUPS, FormerError, convert_client_devices, convert_client_value,
    convert_former_device, convert_former_source, has_former_fields, has_own_limits,
    is_former_version, move_former_import_limit, uses_direct_marketing,
};
use eos_devsettings::gridsettings::grid_connection_settings;
use eos_devsettings::invertersettings::inverter_common_settings;
use eos_devsettings::profile::{
    BatteryProfile, BatteryProfileStore, CurveFactory, InverterProfile, InverterProfileStore,
    ProfileError,
};
use eos_devsettings::profileadapter::PrecomputedCurveFactory;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::{Dict, ModelInstance, Value};

/// A store without profiles: the cases read no computed field.
struct NoProfiles;

impl BatteryProfileStore for NoProfiles {
    fn get(&self, name: &str) -> Result<Arc<dyn BatteryProfile>, ProfileError> {
        Err(ProfileError {
            class: "FileNotFoundError".into(),
            message: format!("No battery profile '{name}'."),
        })
    }
}

impl InverterProfileStore for NoProfiles {
    fn get(&self, name: &str) -> Result<Arc<InverterProfile>, ProfileError> {
        Err(ProfileError {
            class: "FileNotFoundError".into(),
            message: format!("No inverter profile '{name}'."),
        })
    }

    fn curves(&self) -> &dyn CurveFactory {
        &PrecomputedCurveFactory
    }
}

fn battery_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| batteries_common_settings(Arc::new(NoProfiles)))
}

fn inverter_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| inverter_common_settings(Arc::new(NoProfiles)))
}

fn grid_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(grid_connection_settings)
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[battery_class(), inverter_class(), grid_class()]);
        registry
    })
}

/// The class of the settings of a device of `group`.
fn class_of(group: &str) -> &'static Arc<ModelClass> {
    if group == "inverters" {
        inverter_class()
    } else {
        battery_class()
    }
}

/// `cls.model_validate(document)` of a valid document.
fn validated(class: &Arc<ModelClass>, document: &Golden) -> Value {
    model_validate(class, &plain(document), None).expect("a valid document")
}

fn model(value: Value) -> ModelInstance {
    match value {
        Value::Model(model) => *model,
        other => panic!("no model: {other:?}"),
    }
}

/// The devices of a collection by key, `None` for a collection that is `None`.
type Devices = Option<Vec<(String, ModelInstance)>>;

/// The current settings of the target's `_current`.
struct Current {
    /// Per collection, its devices.
    groups: Vec<(&'static str, Devices)>,
    grid: Value,
}

impl Current {
    fn from_golden(spec: &Golden) -> Self {
        let spec = spec.as_map().expect("a dict");
        let groups = FORMER_GROUPS
            .iter()
            .map(|group| {
                let devices = match spec.get(group) {
                    None | Some(Golden::Null) => None,
                    Some(Golden::Map(documents)) => Some(
                        documents
                            .iter()
                            .map(|(key, document)| {
                                (key.clone(), model(validated(class_of(group), document)))
                            })
                            .collect(),
                    ),
                    Some(other) => panic!("no devices: {other:?}"),
                };
                (*group, devices)
            })
            .collect();
        let grid = validated(
            grid_class(),
            spec.get("grid_connection")
                .unwrap_or(&Golden::map::<&str, Golden>([])),
        );
        Self { groups, grid }
    }
}

impl CurrentDevices for Current {
    fn device(&self, group: &str, key: &str) -> Option<&ModelInstance> {
        self.groups
            .iter()
            .find(|(name, _)| *name == group)
            .and_then(|(_, devices)| devices.as_ref())
            .and_then(|devices| devices.iter().find(|(id, _)| id == key))
            .map(|(_, device)| device)
    }

    fn grid_connection(&self) -> &Value {
        &self.grid
    }
}

fn arg<'a>(call: &'a Call, name: &str) -> &'a Golden {
    call.arg(name).expect("an argument")
}

fn decoded(call: &Call, name: &str) -> Value {
    decode(arg(call, name), registry())
}

fn dict(value: Value) -> Dict {
    match value {
        Value::Dict(dict) => dict,
        other => panic!("no dict: {other:?}"),
    }
}

fn text<'a>(call: &'a Call, name: &str) -> &'a str {
    arg(call, name).as_str().expect("a str argument")
}

fn flag(call: &Call, name: &str) -> bool {
    arg(call, name).as_bool().expect("a bool argument")
}

/// `{"same": result is given, "result": encode(result)}` of the target.
fn same_and_result(same: bool, result: Dict) -> Golden {
    Golden::map([
        ("same", Golden::from(same)),
        ("result", encode(&Value::Dict(result))),
    ])
}

/// Replays a case of `function(call) -> outcome`.
fn replay(
    name: &str,
    function: impl Fn(&Call) -> Result<Golden, FormerError>,
) -> Result<(), Error> {
    let mut report = Report::new();
    let case = Case::load(name)?;
    for call in &case.calls {
        report.add(call.compare_outcome(function(call)));
    }
    report.finish();
    Ok(())
}

#[test]
fn is_former_version_case() -> Result<(), Error> {
    replay("devsettings/former/is_former_version", |call| {
        Ok(Golden::from(is_former_version(&decoded(call, "settings"))))
    })
}

#[test]
fn uses_direct_marketing_case() -> Result<(), Error> {
    replay("devsettings/former/uses_direct_marketing", |call| {
        let current = match decoded(call, "current") {
            Value::None => None,
            Value::Dict(attributes) => attributes.get_str("direct_marketing_enabled").cloned(),
            other => panic!("no attributes: {other:?}"),
        };
        Ok(Golden::from(uses_direct_marketing(
            &decoded(call, "settings"),
            current.as_ref(),
        )))
    })
}

#[test]
fn has_former_fields_case() -> Result<(), Error> {
    replay("devsettings/former/has_former_fields", |call| {
        Ok(Golden::from(has_former_fields(
            text(call, "group"),
            &decoded(call, "item"),
        )))
    })
}

#[test]
fn convert_former_device_case() -> Result<(), Error> {
    replay("devsettings/former/convert_former_device", |call| {
        convert_former_device(
            text(call, "group"),
            &dict(decoded(call, "item")),
            flag(call, "complete"),
            flag(call, "direct_marketing"),
        )
        .map(|device| encode(&Value::Dict(device)))
    })
}

#[test]
fn move_former_import_limit_case() -> Result<(), Error> {
    replay("devsettings/former/move_former_import_limit", |call| {
        let mut devices = dict(decoded(call, "devices"));
        if flag(call, "grid_model") {
            let grid = devices.get_str("grid_connection").expect("a grid").clone();
            let grid = model_validate(grid_class(), &grid, None).expect("a valid grid");
            devices.insert(Value::from("grid_connection"), grid);
        }
        move_former_import_limit(&devices).map(|moved| match moved {
            None => same_and_result(true, devices),
            Some(moved) => same_and_result(false, moved),
        })
    })
}

#[test]
fn convert_former_source_case() -> Result<(), Error> {
    let mut report = Report::new();
    let case = Case::load("devsettings/former/convert_former_source")?;
    for call in &case.calls {
        let outcome = convert_former_source(&dict(decoded(call, "settings")))
            .map(|settings| encode(&Value::Dict(settings)));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn has_own_limits_case() -> Result<(), Error> {
    replay("devsettings/former/has_own_limits", |call| {
        let group = text(call, "group");
        let device = model(validated(class_of(group), arg(call, "document")));
        Ok(Golden::from(has_own_limits(&device)))
    })
}

#[test]
fn convert_client_devices_case() -> Result<(), Error> {
    replay("devsettings/former/convert_client_devices", |call| {
        let current = Current::from_golden(arg(call, "current"));
        convert_client_devices(
            &dict(decoded(call, "devices")),
            &current,
            flag(call, "replace"),
            flag(call, "former_version"),
            flag(call, "direct_marketing"),
        )
        .map(|converted| same_and_result(!converted.changed, converted.devices))
    })
}

#[test]
fn convert_client_value_case() -> Result<(), Error> {
    replay("devsettings/former/convert_client_value", |call| {
        let current = Current::from_golden(arg(call, "current"));
        convert_client_value(
            text(call, "path"),
            &decoded(call, "value"),
            &current,
            flag(call, "direct_marketing"),
        )
        .map(|(path, value, limit)| encode(&Value::Tuple(vec![Value::Str(path), value, limit])))
    })
}

/// Takes a nested list apart level by level: a recursive drop of it would need a stack
/// frame per level.
fn drop_nested(mut value: Value) {
    while let Value::List(mut items) = value {
        value = items.pop().unwrap_or(Value::None);
    }
}

/// A dict of one item.
fn one(key: Value, value: Value) -> Dict {
    let mut dict = Dict::new();
    dict.insert(key, value);
    dict
}

/// `convert_former_source` of a curve text of nested arrays: the depth `json.loads` reads,
/// or its exception. Run on a thread with a 2 MiB stack.
#[test]
fn convert_former_source_curve_depth() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/former/convert_former_source_curve_depth")?.calls {
        let depth = usize::try_from(call.arg("depth")?.as_i64()?).unwrap_or(0);
        let worker = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let curve = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
                let inverter = one(Value::from("dc_to_ac_efficiency_curve"), Value::Str(curve));
                let inverters = one(Value::from("i"), Value::Dict(inverter));
                let devices = one(Value::from("inverters"), Value::Dict(inverters));
                let settings = one(Value::from("devices"), Value::Dict(devices));
                convert_former_source(&settings).map(|result| {
                    let mut value = Value::Dict(result);
                    for key in [
                        "devices",
                        "inverters",
                        "i",
                        "profile_adjustment",
                        "dc_to_ac_efficiency_curve",
                    ] {
                        value = match value {
                            Value::Dict(mut dict) => {
                                dict.remove(&Value::from(key)).unwrap_or(Value::None)
                            }
                            _ => Value::None,
                        };
                    }
                    let mut found = 0_i64;
                    let mut level = &value;
                    while let Value::List(items) = level {
                        found += 1;
                        level = items.first().unwrap_or(&Value::None);
                    }
                    drop_nested(value);
                    Golden::Int(found)
                })
            })
            .map_err(|error| Error::Value(error.to_string()))?;
        let outcome = worker
            .join()
            .map_err(|_| Error::Value("the conversion overflowed its stack".into()))?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// The variable that makes [`deep_curve_with_matching_adjustment`] run the conversion.
const DEEP_CURVE_CHILD: &str = "EOS_DEVSETTINGS_DEEP_CURVE_CHILD";

/// Levels of both curves of [`deep_curve_with_matching_adjustment`].
const DEEP_CURVE_LEVELS: usize = 8_000;

/// `convert_former_source` of an inverter whose former curve text and profile adjustment
/// hold the same curve 8,000 levels deep: Python converts it. The conversion copies,
/// compares and drops both on a thread with a 2 MiB stack, in a child process, because a
/// stack overflow aborts the process.
#[test]
fn deep_curve_with_matching_adjustment() {
    if std::env::var_os(DEEP_CURVE_CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args([
                "deep_curve_with_matching_adjustment",
                "--exact",
                "--nocapture",
            ])
            .env(DEEP_CURVE_CHILD, "1")
            .output()
            .expect("the child process");
        assert!(
            output.status.success(),
            "the child failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let worker = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let key = "dc_to_ac_efficiency_curve";
            let text = format!(
                "{}0{}",
                "[".repeat(DEEP_CURVE_LEVELS),
                "]".repeat(DEEP_CURVE_LEVELS)
            );
            let mut curve = Value::from(0);
            for _ in 0..DEEP_CURVE_LEVELS {
                curve = Value::List(vec![curve]);
            }
            let mut inverter = one(Value::from(key), Value::Str(text));
            inverter.insert(
                Value::from("profile_adjustment"),
                Value::Dict(one(Value::from(key), curve)),
            );
            let inverters = one(Value::from("p"), Value::Dict(inverter));
            let devices = one(Value::from("inverters"), Value::Dict(inverters));
            let settings = one(Value::from("devices"), Value::Dict(devices));
            let converted = convert_former_source(&settings).map(Value::Dict);
            eos_devsettings::common::drop_deep(Value::Dict(settings));
            let converted = converted.expect("the conversion");
            let mut found = 0;
            let mut level = &converted;
            for key in ["devices", "inverters", "p", "profile_adjustment", key] {
                level = match level {
                    Value::Dict(dict) => dict.get_str(key).unwrap_or(&Value::None),
                    _ => &Value::None,
                };
            }
            while let Value::List(items) = level {
                found += 1;
                level = items.first().unwrap_or(&Value::None);
            }
            eos_devsettings::common::drop_deep(converted);
            found
        })
        .expect("a thread");
    assert_eq!(worker.join().expect("no panic"), DEEP_CURVE_LEVELS);
}

/// `convert_former_source` of an inverter whose former curve and profile adjustment hold
/// the same curve `depth` levels deep, as nested lists: the depth of the converted curve, or
/// the `RecursionError` of the comparison. Both curves are dropped by `drop_deep`.
fn adjustment_depth(depth: usize) -> Result<i64, FormerError> {
    let key = "dc_to_ac_efficiency_curve";
    let mut former_curve = Value::from(0);
    let mut adjustment_curve = Value::from(0);
    for _ in 0..depth {
        former_curve = Value::List(vec![former_curve]);
        adjustment_curve = Value::List(vec![adjustment_curve]);
    }
    let mut inverter = one(Value::from(key), former_curve);
    inverter.insert(
        Value::from("profile_adjustment"),
        Value::Dict(one(Value::from(key), adjustment_curve)),
    );
    let inverters = one(Value::from("p"), Value::Dict(inverter));
    let devices = one(Value::from("inverters"), Value::Dict(inverters));
    let settings = one(Value::from("devices"), Value::Dict(devices));
    let converted = convert_former_source(&settings);
    eos_devsettings::common::drop_deep(Value::Dict(settings));
    converted.map(|converted| {
        let converted = Value::Dict(converted);
        let mut found = 0;
        let mut level = &converted;
        for key in ["devices", "inverters", "p", "profile_adjustment", key] {
            level = match level {
                Value::Dict(dict) => dict.get_str(key).unwrap_or(&Value::None),
                _ => &Value::None,
            };
        }
        while let Value::List(items) = level {
            found += 1;
            level = items.first().unwrap_or(&Value::None);
        }
        eos_devsettings::common::drop_deep(converted);
        found
    })
}

/// Runs the test `name` again in a child process, which runs `body` on a thread with a
/// 2 MiB stack: a stack overflow aborts the process.
fn in_child(name: &str, body: fn()) {
    if std::env::var_os(DEEP_CURVE_CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args([name, "--exact", "--nocapture"])
            .env(DEEP_CURVE_CHILD, "1")
            .output()
            .expect("the child process");
        assert!(
            output.status.success(),
            "the child failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let worker = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(body)
        .expect("a thread");
    assert!(worker.join().is_ok(), "the child's test failed");
}

/// The recorded depths of a curve in a former field and in the profile adjustment: the
/// comparison of the two raises Python's `RecursionError` beyond its limit.
#[test]
fn convert_former_source_adjustment_depth() {
    in_child("convert_former_source_adjustment_depth", || {
        let mut report = Report::new();
        for call in &Case::load("devsettings/former/convert_former_source_adjustment_depth")
            .expect("the case")
            .calls
        {
            let depth = usize::try_from(call.arg("depth").and_then(Golden::as_i64).unwrap_or(0))
                .unwrap_or(0);
            report.add(call.compare_outcome(adjustment_depth(depth).map(Golden::Int)));
        }
        report.finish();
    });
}

/// The depth boundary of that comparison, pinned to a direct call of
/// `convert_former_source` from a script (the recorder's call path is deeper): Python
/// compares two curves of 9,999 levels and raises `RecursionError` "maximum recursion depth
/// exceeded in comparison" from 10,000.
#[test]
fn convert_former_source_adjustment_depth_boundary() {
    in_child("convert_former_source_adjustment_depth_boundary", || {
        assert_eq!(
            adjustment_depth(9_999).expect("9,999 levels compare"),
            9_999
        );
        let error = adjustment_depth(10_000).expect_err("10,000 levels raise");
        assert_eq!(error.class, "RecursionError");
        assert_eq!(
            error.message,
            "maximum recursion depth exceeded in comparison"
        );
    });
}

/// `json.dumps([A.one, B.two, {A.one: B.two}])` of an `IntEnum` `A` and an `(int, Enum)`
/// `B` is `[1, 2, {"1": 2}]` in Python: both kinds are written as their int.
#[test]
fn dumps_of_int_enums() {
    use eos_pydantic::value::{EnumClass, EnumKind};
    let int_enum = EnumClass::new("A", EnumKind::IntEnum, vec![("one", Value::from(1))]);
    let int_mixin = EnumClass::new("B", EnumKind::IntMixin, vec![("two", Value::from(2))]);
    let first = int_enum.member("one");
    let second = int_mixin.member("two");
    let value = Value::List(vec![
        first.clone(),
        second.clone(),
        Value::Dict(one(first, second)),
    ]);
    let text =
        eos_devsettings::pyjson::dumps(&value, None, &eos_devsettings::pyjson::default_raise)
            .expect("dumps");
    assert_eq!(text, r#"[1, 2, {"1": 2}]"#);
}

/// A lone surrogate that stays in the result of `json.loads` is the typed error
/// `LoneSurrogate` (Python returns the str, a Rust `String` cannot hold it): in a value no
/// duplicate key replaces, in an item, and in a key even when a later equal key replaces its
/// value (Python keeps the first key). A replaced value is not in the result (the golden
/// cases "inverter curve replaced ...").
#[test]
fn surviving_lone_surrogate() {
    for text in [
        r#""\ud800""#,
        r#"{"x":"\ud800"}"#,
        r#"{"x":1,"x":"\ud800"}"#,
        r#"[1,["\udc00"]]"#,
        r#"{"\ud800":1}"#,
        r#"{"\ud800":1,"\ud800":2}"#,
        r#"{"a":{"x":"\ud800","x":1},"b":["\ud800"]}"#,
    ] {
        let error = eos_devsettings::pyjson::loads(text).expect_err(text);
        assert_eq!(error.class, "LoneSurrogate", "{text}");
    }
    for text in [
        r#"{"x":"\ud800","x":1}"#,
        r#"{"a":{"x":["\ud800"],"x":1},"a":{"y":2}}"#,
        r#"[{"x":"\ud800","x":"😀"}]"#,
    ] {
        assert!(eos_devsettings::pyjson::loads(text).is_ok(), "{text}");
    }
}

/// The depth boundary of a former curve text, pinned to a direct call of
/// `convert_former_source` from a script (the recorder's call path is two to three frames
/// deeper and cannot record it): 9,998 nested arrays or objects are read, 9,999 raise
/// Python's `RecursionError`. Run on a 2 MiB thread.
#[test]
fn convert_former_source_curve_depth_boundary() {
    let worker = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            for (container, opening, closing) in [("array", "[", "]"), ("object", r#"{"a":"#, "}")]
            {
                for (depth, reads) in [(9_998, true), (9_999, false)] {
                    let curve = format!("{}0{}", opening.repeat(depth), closing.repeat(depth));
                    let inverter = one(Value::from("dc_to_ac_efficiency_curve"), Value::Str(curve));
                    let inverters = one(Value::from("i"), Value::Dict(inverter));
                    let devices = one(Value::from("inverters"), Value::Dict(inverters));
                    let settings = one(Value::from("devices"), Value::Dict(devices));
                    match convert_former_source(&settings) {
                        Ok(result) => {
                            assert!(reads, "{container} {depth}: read beyond Python's limit");
                            eos_devsettings::common::drop_deep(Value::Dict(result));
                        }
                        Err(error) => {
                            assert!(!reads, "{container} {depth}: {}", error.message);
                            assert_eq!(error.class, "RecursionError");
                            assert_eq!(
                                error.message,
                                format!(
                                    "maximum recursion depth exceeded while decoding a JSON \
                                     {container} from a unicode string"
                                )
                            );
                        }
                    }
                    eos_devsettings::common::drop_deep(Value::Dict(settings));
                }
            }
        })
        .expect("a thread");
    assert!(
        worker.join().is_ok(),
        "the conversion overflowed its stack or failed"
    );
}

/// Sets and frozensets of deeply nested tuples (hashable, so a caller can hand them), as the
/// conversions copy them (`Value::clone`) and drop them (`common::drop_deep`), without a
/// stack frame per level, on a 2 MiB thread, in a child process, because a stack overflow
/// aborts the process.
#[test]
fn copy_and_drop_of_deep_sets() {
    if std::env::var_os(DEEP_CURVE_CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args(["copy_and_drop_of_deep_sets", "--exact", "--nocapture"])
            .env(DEEP_CURVE_CHILD, "1")
            .output()
            .expect("the child process");
        assert!(
            output.status.success(),
            "the child failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let worker = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            for set in [Value::Set as fn(Vec<Value>) -> Value, Value::FrozenSet] {
                let mut value = Value::from(0_i64);
                for _ in 0..DEEP_CURVE_LEVELS {
                    value = set(vec![Value::Tuple(vec![value])]);
                }
                let copy = value.clone();
                let mut levels = 0;
                let mut level = &copy;
                while let Value::Set(items) | Value::FrozenSet(items) = level {
                    let Some(Value::Tuple(inner)) = items.first() else {
                        break;
                    };
                    levels += 1;
                    level = inner.first().unwrap_or(&Value::None);
                }
                assert_eq!(levels, DEEP_CURVE_LEVELS);
                eos_devsettings::common::drop_deep(copy);
                eos_devsettings::common::drop_deep(value);
            }
        })
        .expect("a thread");
    assert!(worker.join().is_ok(), "the copy failed");
}
