//! Values as deep as the inputs of a real installation make them, and deeper: the
//! configuration answers with a result or an error and never ends the process. Each test
//! runs its body on a thread with a 2 MiB stack in a child process (this test binary
//! started again for the one test), so that a stack overflow fails the test instead of
//! aborting the binary.
//!
//! The configuration file and the REST bodies are JSON that the reference reads with
//! `json.loads`, which stops at Python's recursion limit (about 1000 levels): such values
//! reach the models no deeper than that. [`NESTED`] is that depth; the helpers that do not
//! validate (`remove_empty`, `get_json_nested_value`) get [`DEEP`].

mod support;

use std::process::{Command, Stdio};

use eos_config::configmigrate;
use eos_pydantic::stack::drop_deep;
use eos_pydantic::value::{Dict, Value};
use support::World;

/// The variable that tells a child process which test body to run.
const CHILD: &str = "EOS_CONFIG_DEEP_CHILD";

/// The stack of the thread a body runs on: that of a thread Rust spawns by default.
const STACK: usize = 2 << 20;

/// The depth of JSON the reference reads.
const NESTED: usize = 990;

/// A depth far beyond any input.
const DEEP: usize = 100_000;

/// Runs `body` on a thread with a [`STACK`] stack in a child process.
fn in_child(name: &str, body: fn()) {
    if std::env::var(CHILD).as_deref() == Ok(name) {
        let thread = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(body)
            .expect("a thread");
        thread.join().expect("the body passed");
        return;
    }
    let output = Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", name, "--test-threads=1", "--nocapture"])
        .env(CHILD, name)
        .stdin(Stdio::null())
        .output()
        .expect("the child process ran");
    assert!(
        output.status.success(),
        "{name} ended with {}:\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// `depth` nested dicts `{"a": ...}` around `{"b": 0}`.
fn dicts(depth: usize) -> Value {
    let mut value = Value::Dict(Dict::from_str_pairs(vec![("b".to_owned(), Value::from(0))]));
    for _ in 0..depth {
        value = Value::Dict(Dict::from_str_pairs(vec![("a".to_owned(), value)]));
    }
    value
}

/// `{key: value}`.
fn one(key: &str, value: Value) -> Dict {
    Dict::from_str_pairs(vec![(key.to_owned(), value)])
}

/// A configuration in a new folder with `file` as its configuration file, if given.
fn configuration(world: &World, file: Option<&str>) -> eos_config::config::ConfigEos {
    if let Some(text) = file {
        std::fs::write(world.root.join("EOS.config.json"), text).expect("the file");
    }
    world
        .config(
            vec![
                ("EOS_DIR".into(), world.text.clone()),
                ("EOS_CONFIG_DIR".into(), world.text.clone()),
            ],
            Dict::new(),
            &Dict::new(),
        )
        .expect("a configuration")
}

#[test]
fn oversize_configuration_and_backup() {
    let world = World::new("oversize");
    let path = world.root.join("EOS.config.json");
    let size = configmigrate::MAX_CONFIG_BYTES + 1;
    // A sparse file exercises the metadata check without allocating the payload.
    std::fs::File::create(&path).unwrap().set_len(size).unwrap();
    let mut config = configuration(&world, None);
    assert!(config.load_error().unwrap().contains("exceeds"));
    config.autosave().unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), size);
    std::fs::rename(&path, world.root.join("EOS.config.123")).unwrap();
    assert!(
        config
            .revert_settings("123")
            .unwrap_err()
            .to_string()
            .contains("exceeds")
    );
    assert!(
        config
            .list_backups()
            .unwrap_err()
            .to_string()
            .contains("exceeds")
    );
}

#[test]
fn broken_backup_does_not_hide_restorable_settings() {
    let world = World::new("backup-check");
    let mut config = configuration(&world, None);
    config.to_config_file().unwrap();
    let path = world.root.join("EOS.config.json");
    std::fs::copy(&path, world.root.join("EOS.config.123")).unwrap();
    std::fs::write(world.root.join("EOS.config.456"), "{").unwrap();
    for (i, body) in ["null", r#"{"general":3}"#, r#"{"general":{"version":[]}}"#]
        .iter()
        .enumerate()
    {
        std::fs::write(world.root.join(format!("EOS.config.90{i}")), body).unwrap();
    }
    let list = config.verified_backups().unwrap();
    for key in ["900", "901", "902"] {
        assert!(
            matches!(list.get_str(key),Some(Value::Dict(item)) if matches!(item.get_str("invalid"), Some(Value::Bool(true))))
        );
    }
    assert!(list.get_str("123").is_some());
    assert!(
        matches!(list.get_str("456"), Some(Value::Dict(item)) if matches!(item.get_str("invalid"), Some(Value::Bool(true))))
    );
    config.revert_settings("123").unwrap();
}

#[test]
fn deep_configuration_file() {
    in_child("deep_configuration_file", || {
        // Deeper than `json.loads` reads: the reference starts with the defaults.
        let world = World::new("deep-file");
        let text = format!("{}{}", "[".repeat(DEEP), "]".repeat(DEEP));
        let config = configuration(&world, Some(&text));
        assert!(config.load_error().is_some(), "the file is not loaded");
        drop(config);
        // As deep as `json.loads` reads, below a field of the current version.
        let world = World::new("nested-file");
        let text = format!(
            "{{\"general\": {{\"version\": \"{}\"}}, \"utils\": {}0{}}}",
            support::VERSION,
            "{\"a\": ".repeat(NESTED),
            "}".repeat(NESTED)
        );
        std::fs::write(world.root.join("EOS.config.json"), text).expect("the file");
        let made = world.config(
            vec![
                ("EOS_DIR".into(), world.text.clone()),
                ("EOS_CONFIG_DIR".into(), world.text.clone()),
            ],
            Dict::new(),
            &Dict::new(),
        );
        drop(made);
    });
}

#[test]
fn deep_runtime_settings() {
    in_child("deep_runtime_settings", || {
        let world = World::new("deep-runtime");
        let mut config = configuration(&world, None);
        let outcome = config.set_nested_value("general/latitude", &dicts(NESTED));
        assert!(outcome.is_err(), "a dict is no latitude");
        let appliance = Value::Dict(one("deadline_datetime", dicts(NESTED)));
        let appliances = Value::Dict(one("pump", appliance));
        assert!(
            config
                .set_nested_value_detailed("devices/home_appliances", &appliances)
                .is_err()
        );
        let window = Value::Dict(one("duration", dicts(NESTED)));
        let windows = Value::List(vec![window]);
        assert!(
            config
                .set_nested_value_detailed(
                    "elecfee/elecfeefixed/feedin_percent_amt/windows",
                    &windows
                )
                .is_err()
        );
        let outcome = config.set_nested_value("utils", &dicts(NESTED));
        drop(outcome);
        let outcome = config.merge_settings_from_dict(&one("general", dicts(NESTED)));
        drop(outcome);
        let outcome = config.merge_settings_from_dict(&one("nothing", dicts(NESTED)));
        drop(outcome);
        let path = vec!["a"; NESTED].join("/");
        let outcome = config.get_nested_value(&format!("utils/{path}"));
        assert!(outcome.is_err(), "no such setting");
        drop_deep(config.runtime_settings().clone());
    });
}

#[test]
fn deep_migration() {
    in_child("deep_migration", || {
        let world = World::new("deep-migration");
        let config = configuration(&world, None);
        let mut data = one("general", Value::Dict(one("version", Value::from("0.1.0"))));
        data.insert(Value::from("utils"), dicts(NESTED));
        data.insert(Value::from("nothing"), dicts(NESTED));
        let data = Value::Dict(data);
        let migrated =
            configmigrate::migrate_file_data(config.classes(), &data, support::VERSION, &[]);
        if let Ok(migrated) = migrated {
            drop_deep(migrated);
        }
        drop_deep(data);
    });
}

#[test]
fn deep_helpers() {
    in_child("deep_helpers", || {
        let value = dicts(DEEP);
        let Value::Dict(dict) = &value else {
            panic!("a dict");
        };
        let path = vec!["a"; DEEP].join("/");
        let found = configmigrate::get_json_nested_value(dict, &format!("{path}/b"));
        assert!(found.is_some_and(|v| matches!(v, Value::Int(_))));
        let pruned = configmigrate::remove_empty(value);
        drop_deep(pruned);
    });
}
