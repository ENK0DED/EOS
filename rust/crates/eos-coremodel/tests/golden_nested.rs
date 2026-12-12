//! Replays the golden cases of `parity/targets/coremodelnested.py`: the nested-value mixin
//! of `akkudoktoreos/core/pydantic.py` on the models of `parity/coremodelmodels.py`.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::{build, decode, encode, exception, registry, str_arg};
use eos_coremodel::error::PyError;
use eos_coremodel::pydantic::{self as core, PrivateStore};
use eos_parity::{Case, Error, Map, Report, Value as Golden};
use eos_pydantic::model;
use eos_pydantic::value::{Dict, Value};

#[test]
fn get_nested_value_of_every_path_kind() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/nested/get_nested_value")?.calls {
        let instance = build(str_arg(call, "model"), call.arg("data")?);
        let result = core::get_nested_value(&instance, str_arg(call, "path"));
        report.add(call.compare_outcome(result.map(|value| encode(&value))));
    }
    report.finish();
    Ok(())
}

#[test]
fn validate_path_structure_of_every_path_kind() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/nested/validate_path_structure")?.calls {
        let instance = build(str_arg(call, "model"), call.arg("data")?);
        let result = core::validate_path_structure(&instance, str_arg(call, "path"));
        report.add(call.compare_outcome(result.map(|()| Golden::Null)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_key_types_of_every_field() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/nested/get_key_types")?.calls {
        let class = registry().model(str_arg(call, "model"));
        let result = core::get_key_types(class, str_arg(call, "key"))
            .map(|types| Golden::list(types.iter().map(|hint| Golden::from(hint.repr()))));
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn initialize_value_of_every_type() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/nested/initialize_value")?.calls {
        let class = registry().model(str_arg(call, "model"));
        let position = call.arg("position")?.as_usize()?;
        let result = core::get_key_types(class, str_arg(call, "key")).and_then(|types| {
            let hint = types
                .get(position)
                .ok_or_else(|| PyError::index("list index out of range"))?;
            core::initialize_value(hint)
        });
        report.add(call.compare_outcome(
            result.map(|value| value.map_or(Golden::Null, |value| encode(&value))),
        ));
    }
    report.finish();
    Ok(())
}

/// The registry of callbacks as the recorder writes it: `[path, count]` in order.
fn registry_of(instance: &Value, store: &PrivateStore) -> Result<Golden, PyError> {
    let Value::Dict(callbacks) =
        store.get(instance, "nested_value_callbacks", Value::Dict(Dict::new()))?
    else {
        panic!("the registry is a dict");
    };
    Ok(Golden::List(
        callbacks
            .iter()
            .map(|(path, functions)| {
                let count = match functions {
                    Value::List(functions) => functions.len(),
                    _ => 0,
                };
                Golden::List(vec![
                    encode(path),
                    Golden::Int(i64::try_from(count).expect("few callbacks")),
                ])
            })
            .collect(),
    ))
}

#[test]
fn track_nested_value_registers_in_order() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/nested/track_nested_value")?.calls {
        let instance = build(str_arg(call, "model"), call.arg("data")?);
        let mut store = PrivateStore::new();
        let callback = core::function(|_, _, _, _| Ok(()));
        let result = call
            .arg("paths")?
            .as_list()?
            .iter()
            .try_for_each(|path| {
                core::track_nested_value(
                    &instance,
                    &mut store,
                    path.as_str().expect("a path"),
                    &callback,
                )
            })
            .and_then(|()| registry_of(&instance, &store));
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn set_nested_value_changes_validates_and_calls_back() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/nested/set_nested_value")?.calls {
        let mut instance = build(str_arg(call, "model"), call.arg("data")?);
        let mut store = PrivateStore::new();
        let log: Arc<Mutex<Vec<Golden>>> = Arc::default();
        // The address of the instance, for `target is instance`.
        let target = Arc::new(AtomicUsize::new(0));
        let mut callbacks: Vec<(String, Value)> = Vec::new();
        let mut error = None;
        for pair in call.arg("track")?.as_list()? {
            let pair = pair.as_list()?;
            let (tracked, name) = (pair[0].as_str()?, pair[1].as_str()?);
            let callback = match callbacks.iter().find(|(known, _)| known == name) {
                Some((_, callback)) => callback.clone(),
                None => {
                    let (log, target, name_owned) =
                        (Arc::clone(&log), Arc::clone(&target), name.to_owned());
                    let callback = core::function(move |model, set_path, old, new| {
                        let same =
                            std::ptr::from_ref(model) as usize == target.load(Ordering::SeqCst);
                        log.lock().expect("one thread").push(Golden::List(vec![
                            Golden::from(name_owned.as_str()),
                            Golden::Bool(same),
                            Golden::from(set_path),
                            encode(old),
                            encode(new),
                        ]));
                        if name_owned == "raise" {
                            return Err(PyError::value("callback failed"));
                        }
                        Ok(())
                    });
                    callbacks.push((name.to_owned(), callback.clone()));
                    callback
                }
            };
            if let Err(raised) = core::track_nested_value(&instance, &mut store, tracked, &callback)
            {
                panic!("{}: track {tracked}: {raised}", call.place());
            }
        }
        let value = decode(call.arg("value")?);
        target.store(std::ptr::from_ref(&instance) as usize, Ordering::SeqCst);
        if let Err(raised) =
            core::set_nested_value(&mut instance, &mut store, str_arg(call, "path"), &value)
        {
            error = Some(exception(&raised));
        }
        let mut outcome = Map::new();
        outcome.insert("model", encode(&instance));
        outcome.insert("log", Golden::List(log.lock().expect("one thread").clone()));
        outcome.insert("error", error.unwrap_or(Golden::Null));
        report.add(call.compare_result(Golden::Map(outcome)));
    }
    report.finish();
    Ok(())
}

#[test]
fn set_nested_value_reads_the_old_value_as_python_does() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/nested/set_nested_value_reads")?.calls {
        let class = registry().model("Counted");
        let mut instance = match model::model_validate(class, &Value::Dict(Dict::new()), None) {
            Ok(instance) => instance,
            Err(raised) => panic!("{}: Counted(): {raised:?}", call.place()),
        };
        let mut store = PrivateStore::new();
        let callback = core::function(|_, _, _, _| Ok(()));
        for tracked in call.arg("track")?.as_list()? {
            let tracked = tracked.as_str()?;
            if let Err(raised) = core::track_nested_value(&instance, &mut store, tracked, &callback)
            {
                panic!("{}: track {tracked}: {raised}", call.place());
            }
        }
        common::COUNTED_READS.store(0, Ordering::SeqCst);
        let error = core::set_nested_value(
            &mut instance,
            &mut store,
            str_arg(call, "path"),
            &Value::from(3),
        )
        .err()
        .map_or(Golden::Null, |raised| exception(&raised));
        let reads = common::COUNTED_READS.load(Ordering::SeqCst);
        let mut outcome = Map::new();
        outcome.insert("error", error);
        outcome.insert(
            "reads",
            Golden::from(i64::try_from(reads).unwrap_or(i64::MAX)),
        );
        outcome.insert("model", encode(&instance));
        report.add(call.compare_result(Golden::Map(outcome)));
    }
    report.finish();
    Ok(())
}

#[test]
fn set_nested_value_on_a_copy_of_the_registering_instance() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/nested/copy_set_nested_value")?.calls {
        let mut instance = build(str_arg(call, "model"), call.arg("data")?);
        let mut store = PrivateStore::new();
        let log: Arc<Mutex<Vec<Golden>>> = Arc::default();
        // The address of the copy, for `target is copy`.
        let target = Arc::new(AtomicUsize::new(0));
        for pair in call.arg("track")?.as_list()? {
            let pair = pair.as_list()?;
            let (tracked, name) = (pair[0].as_str()?, pair[1].as_str()?.to_owned());
            let (log, target) = (Arc::clone(&log), Arc::clone(&target));
            let callback = core::function(move |model, set_path, old, new| {
                let same = std::ptr::from_ref(model) as usize == target.load(Ordering::SeqCst);
                log.lock().expect("one thread").push(Golden::List(vec![
                    Golden::from(name.as_str()),
                    Golden::Bool(same),
                    Golden::from(set_path),
                    encode(old),
                    encode(new),
                ]));
                Ok(())
            });
            if let Err(raised) = core::track_nested_value(&instance, &mut store, tracked, &callback)
            {
                panic!("{}: track {tracked}: {raised}", call.place());
            }
        }
        for pair in call.arg("before")?.as_list()? {
            let pair = pair.as_list()?;
            let (path, value) = (pair[0].as_str()?, decode(&pair[1]));
            if let Err(raised) = core::set_nested_value(&mut instance, &mut store, path, &value) {
                panic!("{}: set {path}: {raised}", call.place());
            }
        }
        let mut copy = model::model_copy(&instance, None, false);
        let value = decode(call.arg("value")?);
        target.store(std::ptr::from_ref(&copy) as usize, Ordering::SeqCst);
        let error = core::set_nested_value(&mut copy, &mut store, str_arg(call, "path"), &value)
            .err()
            .map_or(Golden::Null, |raised| exception(&raised));
        let mut outcome = Map::new();
        outcome.insert("model", encode(&copy));
        outcome.insert("original", encode(&instance));
        outcome.insert("log", Golden::List(log.lock().expect("one thread").clone()));
        outcome.insert("error", error);
        report.add(call.compare_result(Golden::Map(outcome)));
    }
    report.finish();
    Ok(())
}
