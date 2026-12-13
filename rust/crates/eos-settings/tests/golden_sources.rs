//! Replays the golden cases of `parity/targets/settingssources.py`: the sources of the
//! settings classes of the target, their merge and validation, `json.loads` and the hash
//! of a `str`.

mod child;
#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use common::Registry;
use eos_parity::{Call, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::ext::PathObject;
use eos_pydantic::model;
use eos_pydantic::schema::{
    AliasChoice, AliasPath, Config, Field, Meta, ModelBuilder, ModelClass, PathItem, Type,
    ValidationAlias,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, EnumClass, EnumKind, PyErrorValue, Value};
use eos_settings::config::{PrefixTarget, SettingsConfig, base_settings_model_config};
use eos_settings::env::EnvNone;
use eos_settings::exceptions::{Error as SettingsError, PyError};
use eos_settings::json::{self, JsonConfigSettingsSource, JsonFiles};
use eos_settings::settings::{
    self, BuiltinSources, CustomiseFn, InitArgs, Inputs, SettingsClass, Source,
};
use eos_settings::{deep, fs, pyjson, pyset};

/// The models and settings classes of the target.
struct Classes {
    registry: Registry,
    settings: Vec<SettingsClass>,
}

fn instance(class: &Arc<ModelClass>) -> Value {
    model::model_validate(class, &Value::Dict(Dict::new()), None)
        .unwrap_or_else(|_| panic!("the default of {}", class.name))
}

fn empty_list() -> Value {
    Value::List(Vec::new())
}

fn empty_dict() -> Value {
    Value::Dict(Dict::new())
}

/// A settings model: the config of `BaseSettings` with `strict` and `populate_by_name`.
fn settings_model(
    name: &str,
    strict: bool,
    populate_by_name: bool,
    fields: Vec<(&str, Type, Field)>,
) -> Arc<ModelClass> {
    let mut builder = ModelBuilder::new(name).config(Config {
        strict,
        populate_by_name,
        ..base_settings_model_config()
    });
    for (field, annotation, declared) in fields {
        builder = builder.field(field, annotation, declared);
    }
    builder.build()
}

/// A settings model with its own pydantic config.
fn settings_model_with(
    name: &str,
    config: Config,
    fields: Vec<(&str, Type, Field)>,
) -> Arc<ModelClass> {
    let mut builder = ModelBuilder::new(name).config(config);
    for (field, annotation, declared) in fields {
        builder = builder.field(field, annotation, declared);
    }
    builder.build()
}

fn json_customise(order: &'static str) -> CustomiseFn {
    Arc::new(
        move |class: &SettingsClass, builtin: BuiltinSources, inputs: Inputs<'_>| {
            let json = |class: &SettingsClass| -> Result<Source, SettingsError> {
                Ok(Source::Json(JsonConfigSettingsSource::new(
                    &class.model,
                    &class.config,
                    &JsonFiles::FromConfig,
                    inputs.environ,
                    inputs.cwd,
                )?))
            };
            Ok(match order {
                "init env json" => vec![builtin.init, builtin.env, json(class)?],
                "json init" => vec![json(class)?, builtin.init],
                "json" => vec![json(class)?],
                _ => vec![json(class)?, builtin.init, builtin.env],
            })
        },
    )
}

#[allow(
    clippy::too_many_lines,
    reason = "one declaration per class of the target"
)]
fn classes() -> &'static Classes {
    static CLASSES: OnceLock<Classes> = OnceLock::new();
    CLASSES.get_or_init(|| {
        let mut registry = Registry::default();
        let color = EnumClass::new(
            "Color",
            EnumKind::StrEnum,
            vec![("RED", Value::from("red")), ("GREEN", Value::from("green"))],
        );
        registry
            .enums
            .insert("Color".to_owned(), Arc::clone(&color));
        let level = EnumClass::new(
            "Level",
            EnumKind::IntEnum,
            vec![("LOW", Value::from(1)), ("HIGH", Value::from(2))],
        );
        registry
            .enums
            .insert("Level".to_owned(), Arc::clone(&level));
        let deep = ModelBuilder::new("Deep")
            .field("z", Type::list(Type::Int), Field::default(empty_list()))
            .field(
                "w",
                Type::dict(Type::Str, Type::Float),
                Field::default(empty_dict()),
            )
            .build();
        let sub = ModelBuilder::new("Sub")
            .field("x", Type::Int, Field::default(1))
            .field("y", Type::Str, Field::default("a"))
            .field(
                "deep",
                Type::optional(Type::Model(Arc::clone(&deep))),
                Field::default(Value::None),
            )
            .build();
        let cat = ModelBuilder::new("Cat")
            .field(
                "kind",
                Type::Literal(vec!["cat".into()]),
                Field::default("cat"),
            )
            .field("lives", Type::Int, Field::default(9))
            .build();
        let dog = ModelBuilder::new("Dog")
            .field(
                "kind",
                Type::Literal(vec!["dog".into()]),
                Field::default("dog"),
            )
            .field("bark", Type::Bool, Field::default(true))
            .build();
        let sub_type = || Type::Model(Arc::clone(&sub));
        let nested_fields = || -> Vec<(&str, Type, Field)> {
            vec![
                ("sub", sub_type(), Field::default(instance(&sub))),
                (
                    "opt",
                    Type::optional(sub_type()),
                    Field::default(Value::None),
                ),
                ("items", Type::list(Type::Int), Field::default(empty_list())),
                (
                    "mapping",
                    Type::dict(Type::Str, Type::Int),
                    Field::default(empty_dict()),
                ),
                (
                    "either",
                    Type::Union(vec![Type::Int, Type::list(Type::Int)]),
                    Field::default(0),
                ),
                ("aliased", Type::Int, Field::default(1).alias("ALIASED_KEY")),
                (
                    "choice",
                    Type::Int,
                    Field::default(0).validation_alias(&["first_choice", "second_choice"]),
                ),
                (
                    "pet",
                    Type::Union(vec![
                        Type::Model(Arc::clone(&cat)),
                        Type::Model(Arc::clone(&dog)),
                    ]),
                    Field::default(instance(&cat)).discriminator("kind"),
                ),
            ]
        };
        let nested_config = || SettingsConfig {
            env_prefix: "APP_".into(),
            env_nested_delimiter: Some("__".into()),
            ..SettingsConfig::default()
        };
        let mut settings = Vec::new();
        let mut add = |model: Arc<ModelClass>, config: SettingsConfig, customise| {
            settings.push(SettingsClass {
                model,
                config,
                customise,
            });
        };
        add(
            settings_model(
                "Flat",
                false,
                false,
                vec![
                    ("number", Type::Int, Field::default(1)),
                    ("text", Type::Str, Field::default("x")),
                    (
                        "ratio",
                        Type::optional(Type::Float),
                        Field::default(Value::None),
                    ),
                    ("flag", Type::Bool, Field::default(false)),
                    (
                        "color",
                        Type::Enum(Arc::clone(&color)),
                        Field::default(color.member("RED")),
                    ),
                ],
            ),
            SettingsConfig::default(),
            None,
        );
        add(
            settings_model("Nested", false, false, nested_fields()),
            nested_config(),
            None,
        );
        add(
            settings_model("Partial", false, false, nested_fields()),
            SettingsConfig {
                nested_model_default_partial_update: true,
                ..nested_config()
            },
            None,
        );
        add(
            settings_model(
                "Sensitive",
                false,
                false,
                vec![
                    ("Value", Type::Int, Field::default(0)),
                    ("sub", sub_type(), Field::default(instance(&sub))),
                ],
            ),
            SettingsConfig {
                case_sensitive: true,
                env_prefix: "App_".into(),
                env_nested_delimiter: Some("__".into()),
                ..SettingsConfig::default()
            },
            None,
        );
        add(
            settings_model(
                "NoneStr",
                false,
                false,
                vec![
                    ("number", Type::optional(Type::Int), Field::default(5)),
                    (
                        "sub",
                        Type::optional(sub_type()),
                        Field::default(Value::None),
                    ),
                    (
                        "items",
                        Type::optional(Type::list(Type::Int)),
                        Field::default(Value::None),
                    ),
                    ("text", Type::Str, Field::default("x")),
                ],
            ),
            SettingsConfig {
                env_parse_none_str: Some("null".into()),
                env_ignore_empty: true,
                env_nested_delimiter: Some("__".into()),
                ..SettingsConfig::default()
            },
            None,
        );
        add(
            settings_model(
                "Strict",
                true,
                false,
                vec![
                    ("number", Type::Int, Field::default(0)),
                    ("items", Type::list(Type::Int), Field::default(empty_list())),
                    ("ratio", Type::Float, Field::default(0.0)),
                    ("flag", Type::Bool, Field::default(false)),
                    (
                        "level",
                        Type::Literal(vec![Value::from(1), Value::from(2)]),
                        Field::default(1),
                    ),
                ],
            ),
            SettingsConfig {
                env_nested_delimiter: Some("__".into()),
                ..SettingsConfig::default()
            },
            None,
        );
        add(
            settings_model(
                "Split",
                false,
                false,
                vec![
                    (
                        "deep",
                        Type::dict(Type::Str, Type::Str),
                        Field::default(empty_dict()),
                    ),
                    ("sub", sub_type(), Field::default(instance(&sub))),
                ],
            ),
            SettingsConfig {
                env_nested_delimiter: Some("_".into()),
                env_nested_max_split: Some(1),
                ..SettingsConfig::default()
            },
            None,
        );
        for (name, target) in [
            ("PrefixAll", PrefixTarget::All),
            ("PrefixAlias", PrefixTarget::Alias),
        ] {
            add(
                settings_model(
                    name,
                    false,
                    false,
                    vec![
                        ("aliased", Type::Int, Field::default(0).alias("the_alias")),
                        ("plain", Type::Int, Field::default(0)),
                    ],
                ),
                SettingsConfig {
                    env_prefix: "P_".into(),
                    env_prefix_target: target,
                    ..SettingsConfig::default()
                },
                None,
            );
        }
        add(
            settings_model(
                "Populate",
                false,
                true,
                vec![
                    ("aliased", Type::Int, Field::default(0).alias("the_alias")),
                    (
                        "other",
                        Type::Int,
                        Field::default(0).validation_alias(&["o1", "o2"]),
                    ),
                ],
            ),
            SettingsConfig::default(),
            None,
        );
        add(
            settings_model(
                "NoDecode",
                false,
                false,
                vec![("items", Type::list(Type::Int), Field::default(empty_list()))],
            ),
            SettingsConfig {
                enable_decoding: false,
                ..SettingsConfig::default()
            },
            None,
        );
        add(
            settings_model(
                "FromJson",
                false,
                false,
                vec![
                    ("number", Type::Int, Field::default(1)),
                    ("text", Type::Str, Field::default("x")),
                    ("sub", sub_type(), Field::default(instance(&sub))),
                    ("items", Type::list(Type::Int), Field::default(empty_list())),
                ],
            ),
            SettingsConfig {
                json_file: Some(vec!["config.json".into()]),
                env_nested_delimiter: Some("__".into()),
                ..SettingsConfig::default()
            },
            Some(json_customise("init env json")),
        );
        add(
            settings_model(
                "FromJsonList",
                false,
                false,
                vec![
                    ("number", Type::Int, Field::default(1)),
                    ("sub", sub_type(), Field::default(instance(&sub))),
                ],
            ),
            SettingsConfig {
                json_file: Some(vec!["a.json".into(), "b.json".into()]),
                nested_model_default_partial_update: true,
                ..SettingsConfig::default()
            },
            Some(json_customise("json init")),
        );
        add(
            settings_model(
                "JsonHome",
                false,
                false,
                vec![("number", Type::Int, Field::default(1))],
            ),
            SettingsConfig {
                json_file: Some(vec!["~/home.json".into()]),
                ..SettingsConfig::default()
            },
            Some(json_customise("json")),
        );
        for (name, encoding) in [
            ("JsonEncodingUpper", "UTF-8"),
            ("JsonEncodingOther", "latin-1"),
            ("JsonEncodingDash", "UTF\u{2013}8"),
            ("JsonEncodingNul", "utf-8\0"),
            ("JsonEncodingUnknown", "utf.8"),
            ("JsonEncodingHex", "hex"),
        ] {
            add(
                settings_model(
                    name,
                    false,
                    false,
                    vec![("number", Type::Int, Field::default(1))],
                ),
                SettingsConfig {
                    json_file: Some(vec!["config.json".into()]),
                    json_file_encoding: Some(encoding.into()),
                    ..SettingsConfig::default()
                },
                Some(json_customise("json")),
            );
        }
        for (name, files) in [
            (
                "JsonLongName",
                vec!["config.json".to_owned(), "x".repeat(300)],
            ),
            ("JsonRelativeLong", vec!["a/".repeat(2040) + "x"]),
            ("JsonRelativeTooLong", vec!["a/".repeat(2048) + "x"]),
            ("JsonClosed", vec!["closed/c.json".to_owned()]),
            (
                "JsonNotThere",
                vec![
                    "f/x.json".to_owned(),
                    "a\0b.json".to_owned(),
                    "config.json".to_owned(),
                ],
            ),
        ] {
            add(
                settings_model(
                    name,
                    false,
                    false,
                    vec![("number", Type::Int, Field::default(1))],
                ),
                SettingsConfig {
                    json_file: Some(files),
                    ..SettingsConfig::default()
                },
                Some(json_customise("json")),
            );
        }
        add(
            settings_model(
                "JsonFirst",
                false,
                false,
                vec![
                    ("number", Type::Int, Field::default(1)),
                    ("text", Type::Str, Field::default("x")),
                ],
            ),
            SettingsConfig {
                json_file: Some(vec!["config.json".into()]),
                ..SettingsConfig::default()
            },
            Some(json_customise("json init env")),
        );
        let rated = ModelBuilder::new("Rated")
            .field("Rate", Type::Int, Field::default(0))
            .build();
        add(
            settings_model(
                "Unions",
                false,
                false,
                vec![
                    (
                        "un",
                        Type::dict(
                            Type::Str,
                            Type::Union(vec![Type::Str, Type::list(Type::Int)]),
                        ),
                        Field::default(empty_dict()),
                    ),
                    (
                        "sub",
                        Type::Model(Arc::clone(&rated)),
                        Field::default(instance(&rated)),
                    ),
                    (
                        "flag",
                        Type::optional(Type::StrictBool),
                        Field::default(Value::None),
                    ),
                ],
            ),
            SettingsConfig {
                env_prefix: "P_".into(),
                env_nested_delimiter: Some("__".into()),
                ..SettingsConfig::default()
            },
            None,
        );
        // `_raise_for`: RuntimeError for 1, KeyError for 2.
        let raise_for = Meta::after("_raise_for", |value| {
            let raised = |class: &str, message: &str| {
                Err(FnError::Other(PyErrorValue {
                    class: class.into(),
                    message: message.into(),
                }))
            };
            match value {
                Value::Int(n) if n.as_i64() == Some(1) => raised("RuntimeError", "boom"),
                Value::Int(n) if n.as_i64() == Some(2) => raised("KeyError", "'k'"),
                other => Ok(other.clone()),
            }
        });
        add(
            settings_model(
                "Raising",
                false,
                false,
                vec![(
                    "number",
                    Type::annotated(Type::Int, vec![raise_for]),
                    Field::default(0),
                )],
            ),
            SettingsConfig::default(),
            None,
        );
        add(
            settings_model(
                "EmptyAlias",
                false,
                false,
                vec![
                    ("extra", Type::Int, Field::default(2).alias("")),
                    ("va", Type::Int, Field::default(0).validation_alias_name("")),
                    (
                        "choice",
                        Type::Int,
                        Field::default(0).validation_alias(&["", "c2"]),
                    ),
                ],
            ),
            SettingsConfig {
                env_prefix: "P_".into(),
                ..SettingsConfig::default()
            },
            None,
        );
        let path = |first: &str, rest: Vec<PathItem>| AliasPath::new(first, rest);
        let by_path = |first: &str, rest: Vec<PathItem>| {
            Field::default(0).validation_alias_form(ValidationAlias::Path(path(first, rest)))
        };
        add(
            settings_model(
                "LoneChoice",
                false,
                false,
                vec![
                    ("lone", Type::Int, Field::default(0).validation_alias(&[""])),
                    (
                        "one",
                        Type::Int,
                        Field::default(0).validation_alias(&["only"]),
                    ),
                ],
            ),
            SettingsConfig {
                env_prefix: "P_".into(),
                ..SettingsConfig::default()
            },
            None,
        );
        let path_sub = ModelBuilder::new("PathSub")
            .field("pick", Type::Int, by_path("vals", vec![PathItem::Index(1)]))
            .field(
                "chosen",
                Type::Int,
                Field::default(0).validation_alias_form(ValidationAlias::Choices(vec![
                    AliasChoice::Name("ch".into()),
                    AliasChoice::Path(path("chs", vec![PathItem::Index(0)])),
                ])),
            )
            .build();
        let path_sub_field = || {
            (
                "sub",
                Type::Model(Arc::clone(&path_sub)),
                Field::default(instance(&path_sub)),
            )
        };
        let delimited = || SettingsConfig {
            env_prefix: "P_".into(),
            env_nested_delimiter: Some("__".into()),
            ..SettingsConfig::default()
        };
        add(
            settings_model(
                "AliasPaths",
                false,
                false,
                vec![
                    (
                        "first",
                        Type::Int,
                        by_path("pair", vec![PathItem::Index(0)]),
                    ),
                    (
                        "second",
                        Type::Int,
                        Field::default(0).validation_alias_form(ValidationAlias::Choices(vec![
                            AliasChoice::Name("sec".into()),
                            AliasChoice::Path(path("pair", vec![PathItem::Index(1)])),
                        ])),
                    ),
                    (
                        "third",
                        Type::Int,
                        Field::default(0).validation_alias_form(ValidationAlias::Choices(vec![
                            AliasChoice::Path(path("deep", vec![PathItem::Key("k".into())])),
                            AliasChoice::Path(path("other", vec![PathItem::Index(0)])),
                        ])),
                    ),
                    ("whole", Type::Int, by_path("whole_key", Vec::new())),
                    (
                        "fourth",
                        Type::Int,
                        Field::default(0).validation_alias_form(ValidationAlias::Choices(vec![
                            AliasChoice::Path(path("fp", vec![PathItem::Index(0)])),
                            AliasChoice::Name("fname".into()),
                        ])),
                    ),
                    path_sub_field(),
                ],
            ),
            delimited(),
            None,
        );
        add(
            settings_model_with(
                "ByName",
                Config {
                    validate_by_alias: Some(false),
                    ..base_settings_model_config()
                },
                vec![
                    ("aliased", Type::Int, Field::default(0).alias("the_alias")),
                    ("pathed", Type::Int, by_path("pp", vec![PathItem::Index(0)])),
                    path_sub_field(),
                ],
            ),
            delimited(),
            None,
        );
        add(
            settings_model_with(
                "ByAliasAndName",
                Config {
                    validate_by_name: Some(true),
                    ..base_settings_model_config()
                },
                vec![
                    ("aliased", Type::Int, Field::default(0).alias("the_alias")),
                    (
                        "one",
                        Type::Int,
                        Field::default(0).validation_alias(&["only"]),
                    ),
                    ("pathed", Type::Int, by_path("pp", vec![PathItem::Index(0)])),
                ],
            ),
            SettingsConfig::default(),
            None,
        );
        add(
            settings_model(
                "BareDict",
                false,
                false,
                vec![
                    ("bare", Type::bare_dict(), Field::default(empty_dict())),
                    (
                        "typed",
                        Type::dict(Type::Any, Type::Any),
                        Field::default(empty_dict()),
                    ),
                ],
            ),
            delimited(),
            None,
        );
        let leveled = ModelBuilder::new("Leveled")
            .field(
                "level",
                Type::optional(Type::Literal(vec![level.member("HIGH")])),
                Field::default(Value::None),
            )
            .field(
                "plain",
                Type::optional(Type::Literal(vec![Value::from(2)])),
                Field::default(Value::None),
            )
            .build();
        add(
            settings_model(
                "Levels",
                false,
                false,
                vec![(
                    "sub",
                    Type::Model(Arc::clone(&leveled)),
                    Field::default(instance(&leveled)),
                )],
            ),
            delimited(),
            None,
        );
        add(
            settings_model(
                "Deeper",
                false,
                false,
                vec![
                    ("items", Type::list(Type::Any), Field::default(empty_list())),
                    (
                        "obj",
                        Type::dict(Type::Str, Type::Any),
                        Field::default(empty_dict()),
                    ),
                    ("sub", sub_type(), Field::default(instance(&sub))),
                    ("filed", Type::Any, Field::default(Value::None)),
                    ("given", Type::Any, Field::default(Value::None)),
                    (
                        "flag",
                        Type::optional(Type::StrictBool),
                        Field::default(Value::None),
                    ),
                ],
            ),
            SettingsConfig {
                env_prefix: "P_".into(),
                env_nested_delimiter: Some("__".into()),
                json_file: Some(vec!["deep.json".into()]),
                nested_model_default_partial_update: true,
                ..SettingsConfig::default()
            },
            Some(json_customise("init env json")),
        );
        add(
            settings_model(
                "Container",
                false,
                false,
                vec![
                    ("given", Type::Any, Field::default(Value::None)),
                    (
                        "obj",
                        Type::dict(Type::Str, Type::Any),
                        Field::default(empty_dict()),
                    ),
                ],
            ),
            SettingsConfig {
                env_prefix: "P_".into(),
                env_nested_delimiter: Some("__".into()),
                ..SettingsConfig::default()
            },
            None,
        );
        registry.add(&[&deep, &sub, &cat, &dog, &rated, &path_sub, &leveled]);
        let models: Vec<Arc<ModelClass>> = settings.iter().map(|s| Arc::clone(&s.model)).collect();
        registry.add(&models.iter().collect::<Vec<_>>());
        Classes { registry, settings }
    })
}

fn settings_class(name: &str) -> &'static SettingsClass {
    classes()
        .settings
        .iter()
        .find(|class| class.model.name == name)
        .unwrap_or_else(|| panic!("no settings class {name}"))
}

/// `_encode`: the golden form, an `EnvNoneType` as `["env_none", text]`.
fn encode(value: &Value) -> Golden {
    let tagged = |tag: &str, items: Vec<Golden>| {
        let mut list = vec![Golden::Str(tag.to_owned())];
        list.extend(items);
        Golden::List(list)
    };
    match value {
        Value::Ext(ext) => match ext.0.as_any().downcast_ref::<EnvNone>() {
            Some(none) => tagged("env_none", vec![Golden::Str(none.0.clone())]),
            None => common::encode(value),
        },
        Value::Dict(dict) => {
            if dict.iter().all(|(k, _)| matches!(k, Value::Str(_))) {
                let mut map = Map::new();
                for (key, item) in dict.iter() {
                    if let Value::Str(key) = key {
                        map.insert(key.clone(), encode(item));
                    }
                }
                Golden::Map(map)
            } else {
                tagged(
                    "dict",
                    dict.iter()
                        .map(|(k, v)| Golden::List(vec![common::encode(k), encode(v)]))
                        .collect(),
                )
            }
        }
        Value::List(items) => tagged("list", items.iter().map(encode).collect()),
        _ => common::encode(value),
    }
}

/// A temporary working folder with the files of a call, removed when dropped.
struct World {
    root: PathBuf,
    unreadable: Vec<PathBuf>,
}

impl World {
    fn new(files: &Map, unreadable: &[Golden]) -> Result<Self, Error> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "eos-settings-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let io = |e: std::io::Error| Error::Value(e.to_string());
        std::fs::create_dir_all(&root).map_err(io)?;
        let mut world = Self {
            root,
            unreadable: Vec::new(),
        };
        for (name, data) in files.iter() {
            let path = world.root.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(io)?;
            }
            std::fs::write(&path, data.as_bytes()?).map_err(io)?;
        }
        for name in unreadable {
            let path = world.root.join(name.as_str()?);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).map_err(io)?;
            world.unreadable.push(path);
        }
        Ok(world)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for path in &self.unreadable {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn init_args(options: &Map, values: Dict) -> Result<InitArgs, Error> {
    let mut args = InitArgs {
        values,
        ..InitArgs::default()
    };
    for (key, value) in options.iter() {
        match key.as_str() {
            "_case_sensitive" => args.case_sensitive = Some(value.as_bool()?),
            "_nested_model_default_partial_update" => {
                args.nested_model_default_partial_update = Some(value.as_bool()?);
            }
            "_env_prefix" => args.env_prefix = Some(value.as_str()?.to_owned()),
            "_env_prefix_target" => {
                args.env_prefix_target = Some(match value.as_str()? {
                    "all" => PrefixTarget::All,
                    "alias" => PrefixTarget::Alias,
                    _ => PrefixTarget::Variable,
                });
            }
            "_env_ignore_empty" => args.env_ignore_empty = Some(value.as_bool()?),
            "_env_nested_delimiter" => {
                args.env_nested_delimiter = Some(value.as_str()?.to_owned());
            }
            "_env_nested_max_split" => args.env_nested_max_split = Some(value.as_i64()?),
            "_env_parse_none_str" => args.env_parse_none_str = Some(value.as_str()?.to_owned()),
            "_env_parse_enums" => args.env_parse_enums = Some(value.as_bool()?),
            other => return Err(Error::Value(format!("unknown option {other}"))),
        }
    }
    Ok(args)
}

fn map_arg<'a>(call: &'a Call, name: &str) -> Result<&'a Map, Error> {
    match call.arg(name)? {
        Golden::Map(map) => Ok(map),
        other => Err(Error::Value(format!("{name}: not a map: {other:?}"))),
    }
}

/// `build(settings, environ, files, unreadable, init, options)`.
/// Builds the class of `call` in its world; with `in_world`, the working directory of the
/// process is the world while it builds, as in the recorder.
fn build(call: &Call, in_world: bool) -> Result<Result<(), eos_parity::Mismatch>, Error> {
    let registry = &classes().registry;
    let class = settings_class(call.arg("settings")?.as_str()?);
    let world = World::new(map_arg(call, "files")?, call.arg("unreadable")?.as_list()?)?;
    let root = world.root.to_string_lossy().into_owned();
    let mut environ = Vec::new();
    for pair in call.arg("environ")?.as_list()? {
        let pair = pair.as_list()?;
        environ.push((
            pair[0].as_str()?.to_owned(),
            pair[1].as_str()?.replace("<root>", &root),
        ));
    }
    let Value::Dict(values) = common::decode(call.arg("init")?, registry) else {
        return Err(Error::Value("init is not a dict".into()));
    };
    let args = init_args(map_arg(call, "options")?, values)?;
    let inputs = Inputs {
        environ: &environ,
        cwd: Path::new(&root),
    };
    let io = |e: std::io::Error| Error::Value(e.to_string());
    let saved_cwd = std::env::current_dir().map_err(io)?;
    if in_world {
        std::env::set_current_dir(&world.root).map_err(io)?;
    }
    let outcome = (|| -> Result<Golden, SettingsError> {
        let (sources, init_kwargs) = settings::settings_init_sources(class, &args, inputs)?;
        let built = settings::settings_build_values(class, &sources, &init_kwargs)?;
        let states = built
            .states
            .iter()
            .map(|(name, state)| {
                Golden::List(vec![
                    Golden::Str(name.clone()),
                    encode(&Value::Dict(Dict::clone(state))),
                ])
            })
            .collect();
        let validated = match settings::validate(class, &built.values).map(deep::Deep::into_inner) {
            Ok(instance) => Golden::map([("ok", common::instance_outcome(&instance, registry))]),
            Err(SettingsError::Validation(error)) => {
                Golden::map([("error", common::error_outcome(&error))])
            }
            Err(other) => return Err(other),
        };
        Ok(Golden::map([
            ("states", Golden::List(states)),
            ("values", encode(&Value::Dict(Dict::clone(&built.values)))),
            ("outcome", validated),
        ]))
    })();
    std::env::set_current_dir(saved_cwd).map_err(io)?;
    drop(world);
    Ok(match outcome {
        Ok(result) => call.compare_result(result),
        Err(error) => call.compare_raised(&error),
    })
}

#[test]
fn construct() -> Result<(), Error> {
    let registry = &classes().registry;
    let mut report = Report::new();
    for call in &Case::load("settings/sources/construct")?.calls {
        let class = settings_class(call.arg("settings")?.as_str()?);
        let world = World::new(map_arg(call, "files")?, &[])?;
        let root = world.root.to_string_lossy().into_owned();
        let mut environ = Vec::new();
        for pair in call.arg("environ")?.as_list()? {
            let pair = pair.as_list()?;
            environ.push((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned()));
        }
        let Value::Dict(values) = common::decode(call.arg("init")?, registry) else {
            return Err(Error::Value("init is not a dict".into()));
        };
        let args = init_args(map_arg(call, "options")?, values)?;
        let inputs = Inputs {
            environ: &environ,
            cwd: Path::new(&root),
        };
        let outcome = match settings::construct(class, &args, inputs) {
            Ok(instance) => Golden::map([("ok", common::instance_outcome(&instance, registry))]),
            Err(SettingsError::Validation(error)) => {
                Golden::map([("error", common::error_outcome(&error))])
            }
            Err(error) => {
                report.add(call.compare_raised(&error));
                continue;
            }
        };
        drop(world);
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

fn replay_build(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        report.add(build(call, false)?);
    }
    report.finish();
    Ok(())
}

#[test]
fn sources_of_settings_classes() -> Result<(), Error> {
    replay_build("settings/sources/build")
}

/// The build of each class with a JSON file in a child process whose working directory
/// is the world of the call, as in the recorder, so that relative names reach the system
/// as they are (a name of 4,081 bytes is below `PATH_MAX` only by itself). The other
/// build cases pass a working folder that is not that of the process.
#[test]
fn json_files() {
    child::on_small_stack("json_files", || -> Result<(), Error> {
        let mut report = Report::new();
        for call in &Case::load("settings/sources/json/build")?.calls {
            report.add(build(call, true)?);
        }
        report.finish();
        Ok(())
    });
}

/// Nesting up to which `shape` gives the whole value.
const SHAPE_DEPTH: usize = 50;

/// `_depth`: the levels of lists and dicts in a value, an empty one counting one.
fn depth(value: &Value) -> usize {
    let mut deepest = 0;
    let mut pending = vec![(value, 1)];
    while let Some((item, level)) = pending.pop() {
        match item {
            Value::List(items) => {
                deepest = deepest.max(level);
                pending.extend(items.iter().map(|i| (i, level + 1)));
            }
            Value::Dict(dict) => {
                deepest = deepest.max(level);
                pending.extend(dict.iter().map(|(_, i)| (i, level + 1)));
            }
            _ => {}
        }
    }
    deepest
}

/// `_shape`: the golden form of a value, or the summary of one nested deeper than
/// `SHAPE_DEPTH`.
fn shape(value: &Value) -> Golden {
    if depth(value) <= SHAPE_DEPTH {
        return Golden::map([("value", encode(value))]);
    }
    if let Value::Dict(dict) = value
        && dict.len() != 1
    {
        return Golden::map([("dict", shapes(dict))]);
    }
    let mut runs: Vec<(&str, Golden, i64)> = Vec::new();
    let mut value = value;
    loop {
        let (kind, key, next) = match value {
            Value::List(items) if items.len() == 1 => ("list", Golden::Null, &items[0]),
            Value::Dict(dict) if dict.len() == 1 => match dict.iter().next() {
                Some((key, item)) => ("dict", common::encode(key), item),
                None => break,
            },
            _ => break,
        };
        match runs.last_mut() {
            Some(run) if run.0 == kind && run.1 == key => run.2 += 1,
            _ => runs.push((kind, key, 1)),
        }
        value = next;
    }
    let runs = runs
        .into_iter()
        .map(|(kind, key, count)| {
            Golden::List(vec![Golden::Str(kind.into()), key, Golden::Int(count)])
        })
        .collect();
    Golden::map([("chain", Golden::List(runs)), ("end", shape(value))])
}

/// `{key: _shape(value)}` of a dict of `str` keys.
fn shapes(dict: &Dict) -> Golden {
    let mut map = Map::new();
    for (key, item) in dict.iter() {
        if let Value::Str(key) = key {
            map.insert(key.clone(), shape(item));
        }
    }
    Golden::Map(map)
}

/// `_in_lists(level)`: `Sub(x=2)` in `level - 1` nested lists.
fn in_lists(level: i64) -> Result<Value, Error> {
    let sub = settings_class("Deeper")
        .model
        .field("sub")
        .and_then(|field| match &field.annotation {
            Type::Model(class) => Some(Arc::clone(class)),
            _ => None,
        })
        .ok_or_else(|| Error::Value("no Sub".into()))?;
    let x = Dict::from_str_pairs(vec![("x".into(), Value::from(2))]);
    let mut value = model::model_validate(&sub, &Value::Dict(x), None)
        .map_err(|_| Error::Value("Sub(x=2)".into()))?;
    for _ in 1..level {
        value = Value::List(vec![value]);
    }
    Ok(value)
}

/// `build_deep(settings, environ, files, init, model_level)`.
fn build_deep(call: &Call) -> Result<Result<(), eos_parity::Mismatch>, Error> {
    let class = settings_class(call.arg("settings")?.as_str()?);
    let world = World::new(map_arg(call, "files")?, &[])?;
    let root = world.root.to_string_lossy().into_owned();
    let mut environ = Vec::new();
    for pair in call.arg("environ")?.as_list()? {
        let pair = pair.as_list()?;
        environ.push((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned()));
    }
    let Ok(Value::Dict(mut values)) = pyjson::loads(call.arg("init")?.as_str()?) else {
        return Err(Error::Value("init is not a JSON object".into()));
    };
    if let Golden::Int(level) = call.arg("model_level")? {
        values.insert(Value::from("given"), in_lists(*level)?);
    }
    let args = InitArgs {
        values,
        ..InitArgs::default()
    };
    let inputs = Inputs {
        environ: &environ,
        cwd: Path::new(&root),
    };
    let outcome = (|| -> Result<Golden, SettingsError> {
        let (sources, init_kwargs) = settings::settings_init_sources(class, &args, inputs)?;
        let built = settings::settings_build_values(class, &sources, &init_kwargs)?;
        let states = built
            .states
            .iter()
            .map(|(name, state)| Golden::List(vec![Golden::Str(name.clone()), shapes(state)]))
            .collect();
        let validated = match settings::validate(class, &built.values).map(deep::Deep::into_inner) {
            Ok(Value::Model(instance)) => {
                let mut fields = Dict::new();
                for field in &class.model.fields {
                    let value = instance.get(&field.name).cloned().unwrap_or(Value::None);
                    fields.insert(Value::Str(field.name.clone()), value);
                }
                Golden::map([("ok", shapes(&fields))])
            }
            Ok(_) => return Err(SettingsError::NotPorted("an instance")),
            Err(SettingsError::Validation(error)) => {
                Golden::map([("error", common::error_outcome(&error))])
            }
            Err(other) => return Err(other),
        };
        Ok(Golden::map([
            ("states", Golden::List(states)),
            ("values", shapes(&built.values)),
            ("validated", validated),
        ]))
    })();
    drop(world);
    Ok(match outcome {
        Ok(result) => call.compare_result(result),
        Err(error) => call.compare_raised(&error),
    })
}

/// The deep builds on a thread of 2 MiB: a stack overflow ends the child process.
#[test]
fn deep_builds() {
    child::on_small_stack("deep_builds", || -> Result<(), Error> {
        let mut report = Report::new();
        for call in &Case::load("settings/sources/build_deep")?.calls {
            report.add(build_deep(call)?);
        }
        report.finish();
        Ok(())
    });
}

/// The deepest JSON `pyjson::loads` decodes (`MAX_DEPTH`, 9998 levels; the recorder decodes
/// 9000 in every caller, see `rust/PORTING.md`) from the environment and a file, also below
/// 9000 nested delimiters, builds and validates on a 2 MiB thread.
#[test]
fn deepest_json() {
    child::on_small_stack("deepest_json", || -> Result<(), SettingsError> {
        const MAX: usize = 9998;
        let deep_list = format!("{}0{}", "[".repeat(MAX), "]".repeat(MAX));
        let deep_object = format!("{}0{}", "{\"k\": ".repeat(MAX), "}".repeat(MAX));
        let below = "__k".repeat(9000);
        let class = settings_class("Deeper");
        let root =
            std::env::temp_dir().join(format!("eos-settings-deepest-{}", std::process::id()));
        std::fs::create_dir_all(&root).map_err(|e| PyError::new("OSError", e.to_string()))?;
        // The object of the file is one of the levels.
        let in_file = &deep_object[6..deep_object.len() - 1];
        std::fs::write(root.join("deep.json"), format!("{{\"filed\": {in_file}}}"))
            .map_err(|e| PyError::new("OSError", e.to_string()))?;
        let environ = vec![
            ("P_ITEMS".to_owned(), deep_list.clone()),
            (format!("P_OBJ{below}"), deep_list),
            // Merged with the delimiters along 9000 levels, where Python raises
            // `RecursionError` in `deep_update`.
            ("P_OBJ".to_owned(), deep_object),
        ];
        let inputs = Inputs {
            environ: &environ,
            cwd: &root,
        };
        let (sources, init_kwargs) =
            settings::settings_init_sources(class, &InitArgs::default(), inputs)?;
        let built = settings::settings_build_values(class, &sources, &init_kwargs)?;
        let _ = std::fs::remove_dir_all(&root);
        let levels = |key: &str| built.values.get_str(key).map_or(0, deep::depth);
        let found = (levels("items"), levels("obj"), levels("filed"));
        if found != (MAX, 9000 + MAX, MAX - 1) {
            return Err(PyError::new("AssertionError", format!("{found:?}")).into());
        }
        let instance = settings::validate(class, &built.values)?;
        drop(instance);
        drop(built);
        Ok(())
    });
}

/// `_deep_value(spec)`: `0` in nested lists or dicts of `"a"`, a settings instance holding
/// such a value as `given`, or the spec itself.
fn deep_value(spec: &Golden) -> Result<Value, Error> {
    let nested = |count: &Golden, wrap: fn(Value) -> Value| -> Result<Value, Error> {
        let Golden::Int(count) = count else {
            return Err(Error::Value("a count".into()));
        };
        Ok((0..*count).fold(Value::from(0), |value, _| wrap(value)))
    };
    let Golden::List(items) = spec else {
        return Ok(common::decode(spec, &classes().registry));
    };
    match (items.first().map(Golden::as_str), items.as_slice()) {
        (Some(Ok("lists")), [_, count]) => nested(count, |v| Value::List(vec![v])),
        (Some(Ok("dicts")), [_, count]) => nested(count, |v| {
            Value::Dict(Dict::from_str_pairs(vec![("a".into(), v)]))
        }),
        (Some(Ok("model")), [_, name, inner]) => {
            let args = InitArgs {
                values: Dict::from_str_pairs(vec![("given".into(), deep_value(inner)?)]),
                ..InitArgs::default()
            };
            let inputs = Inputs {
                environ: &[],
                cwd: Path::new("."),
            };
            let instance = settings::construct(settings_class(name.as_str()?), &args, inputs)
                .map_err(|e| Error::Value(e.to_string()))?;
            deep::drop_dict(args.values);
            Ok(instance.into_inner())
        }
        _ => Err(Error::Value("an unknown spec".into())),
    }
}

/// `_deep_shape`: `shape` of a value that may be a model.
fn deep_shape(value: &Value) -> Golden {
    let Value::Model(instance) = value else {
        return shape(value);
    };
    let mut fields = Map::new();
    for field in &instance.class.fields {
        let item = instance.get(&field.name).unwrap_or(&Value::None);
        fields.insert(field.name.clone(), deep_shape(item));
    }
    let set = instance.fields_set_sorted().into_iter().map(Golden::Str);
    Golden::map([
        ("model", Golden::Str(instance.class.name.clone())),
        ("fields_set", Golden::List(set.collect())),
        ("fields", Golden::Map(fields)),
    ])
}

/// `construct_deep(settings, environ, init)`: built, compared and dropped on the thread of
/// the caller.
fn construct_deep_call(call: &Call) -> Result<Result<(), eos_parity::Mismatch>, Error> {
    let class = settings_class(call.arg("settings")?.as_str()?);
    let mut environ = Vec::new();
    for variable in call.arg("environ")?.as_list()? {
        let [prefix, unit, Golden::Int(count), value] = variable.as_list()? else {
            return Err(Error::Value("[prefix, unit, count, value]".into()));
        };
        let count = usize::try_from(*count).map_err(|e| Error::Value(e.to_string()))?;
        let (prefix, repeated, value) = (
            prefix.as_str()?,
            unit.as_str()?.repeat(count),
            value.as_str()?,
        );
        environ.push(if value.is_empty() {
            (prefix.to_owned(), repeated)
        } else {
            (format!("{prefix}{repeated}"), value.to_owned())
        });
    }
    let mut values = Dict::new();
    for (key, spec) in map_arg(call, "init")? {
        values.insert(Value::Str(key.clone()), deep_value(spec)?);
    }
    let args = InitArgs {
        values,
        ..InitArgs::default()
    };
    let inputs = Inputs {
        environ: &environ,
        cwd: Path::new("."),
    };
    let outcome = match settings::construct(class, &args, inputs) {
        Ok(instance) => call.compare_result(deep_shape(&instance)),
        Err(error) => call.compare_raised(&error),
    };
    deep::drop_dict(args.values);
    Ok(outcome)
}

/// Values 30000 levels deep below nested delimiters and in a model given as init, built and
/// dropped on a thread of 2 MiB: a stack overflow ends the child process.
#[test]
fn construct_deep() {
    child::on_small_stack("construct_deep", || -> Result<(), Error> {
        let mut report = Report::new();
        for call in &Case::load("settings/sources/construct_deep")?.calls {
            report.add(construct_deep_call(call)?);
        }
        report.finish();
        Ok(())
    });
}

/// `0` in `levels` nested dicts of the key `"a"`.
fn nested_dicts(levels: usize) -> Value {
    (0..levels).fold(Value::from(0), |value, _| {
        Value::Dict(Dict::from_str_pairs(vec![("a".into(), value)]))
    })
}

/// The walks of `deep` on a thread of 2 MiB: the copy of init values holding a model of
/// 9000 nested lists, the drop of a model holding 30000 nested dicts, and the drop of 30000
/// nested dicts. A walk that recurses ends the child process with a stack overflow.
#[test]
fn deep_walks() {
    child::on_small_stack("deep_walks", || -> Result<(), SettingsError> {
        let class = settings_class("Container");
        let lists = (0..9000).fold(Value::from(0), |value, _| Value::List(vec![value]));
        let given = Dict::from_str_pairs(vec![("given".into(), lists)]);
        let held = settings::validate(class, &given)?;
        deep::drop_dict(given);
        let init = Dict::from_str_pairs(vec![("given".into(), held.into_inner())]);
        let copy = Value::Dict(init.clone());
        // The dict, the model and the lists.
        let levels = deep::depth(&copy);
        deep::drop_value(copy);
        let given = Dict::from_str_pairs(vec![("given".into(), nested_dicts(30000))]);
        let held = settings::validate(class, &given)?;
        deep::drop_dict(given);
        let dict_levels = deep::depth(&held);
        deep::drop_value(held.into_inner());
        deep::drop_value(nested_dicts(30000));
        deep::drop_dict(init);
        if (levels, dict_levels) != (9002, 30001) {
            return Err(PyError::new("AssertionError", format!("{levels} {dict_levels}")).into());
        }
        Ok(())
    });
}

/// The golden form of `loads`: the value, or the depth and the innermost value of one
/// nested deeper than `LOADS_DEPTH`.
fn loads_outcome(value: &Value) -> Golden {
    const LOADS_DEPTH: i64 = 50;
    let mut depth = 0;
    let mut leaf = value;
    loop {
        match leaf {
            Value::List(items) if !items.is_empty() => leaf = &items[0],
            Value::Dict(dict) if !dict.is_empty() => {
                leaf = dict.iter().next().map(|(_, v)| v).unwrap_or(leaf);
            }
            _ => break,
        }
        depth += 1;
    }
    if matches!(leaf, Value::List(_) | Value::Dict(_)) {
        depth += 1;
    }
    if depth <= LOADS_DEPTH {
        Golden::map([("value", common::encode(value))])
    } else {
        Golden::map([
            ("depth", Golden::Int(depth)),
            ("leaf", common::encode(leaf)),
        ])
    }
}

#[test]
fn json_loads() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/sources/pyjson/loads")?.calls {
        let text = call.arg("text")?.as_str()?;
        report.add(match pyjson::loads(text) {
            Ok(value) => call.compare_result(loads_outcome(&value)),
            // Python's value holds a lone surrogate: the recorder's `{"lone_surrogate": true}`.
            Err(pyjson::JsonError::LoneSurrogate) => {
                call.compare_result(Golden::map([("lone_surrogate", Golden::Bool(true))]))
            }
            Err(error) => call.compare_raised(&error),
        });
    }
    report.finish();
    Ok(())
}

#[test]
fn expanduser() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/sources/json/expanduser")?.calls {
        let path = PathObject::new(call.arg("path")?.as_str()?, true).text;
        let environ = vec![("HOME".to_owned(), call.arg("home")?.as_str()?.to_owned())];
        report.add(match json::expanduser(&path, &environ) {
            Ok(expanded) => call.compare_result(Golden::Str(expanded)),
            Err(error) => call.compare_raised(&error),
        });
    }
    report.finish();
    Ok(())
}

/// A check of module `fs`: the name on disk and the name Python shows.
type PathCheck = fn(&Path, &std::ffi::OsStr) -> Result<bool, SettingsError>;

/// `exists`, `is_file` and `is_dir` of module `fs` on a name of `Path(name)`, in a world
/// with a file below a folder and a folder that cannot be entered.
#[test]
fn path_checks() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/sources/fs/path_checks")?.calls {
        let world = World::new(map_arg(call, "files")?, call.arg("unreadable")?.as_list()?)?;
        let name = PathObject::new(call.arg("name")?.as_str()?, true).text;
        let path = world.root.join(&name);
        let shown = std::ffi::OsStr::new(&name);
        let checks: [(&str, PathCheck); 3] = [
            ("exists", fs::exists),
            ("is_file", fs::is_file),
            ("is_dir", fs::is_dir),
        ];
        let mut result = Map::new();
        for (check, function) in checks {
            let outcome = match function(&path, shown) {
                Ok(answer) => Golden::Bool(answer),
                Err(SettingsError::Py(error)) => Golden::List(vec![
                    Golden::Str(error.class.into()),
                    Golden::Str(error.message),
                ]),
                Err(other) => return Err(Error::Value(other.to_string())),
            };
            result.insert(check.to_owned(), outcome);
        }
        drop(world);
        report.add(call.compare_result(Golden::Map(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn is_utf8_encoding() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/sources/json/is_utf8_encoding")?.calls {
        report.add(match json::is_utf8_encoding(call.arg("name")?.as_str()?) {
            Ok(utf8) => call.compare_result(Golden::Bool(utf8)),
            Err(error) => call.compare_raised(&error),
        });
    }
    report.finish();
    Ok(())
}

#[test]
fn str_hash() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/sources/pyset/str_hash")?.calls {
        let text = call.arg("text")?.as_str()?;
        report.add(call.compare_result(Golden::Int(eos_pydantic::value::str_hash(text))));
    }
    report.finish();
    Ok(())
}

#[test]
fn set_order() -> Result<(), Error> {
    let strings = |value: &Golden| -> Result<Vec<String>, Error> {
        value
            .as_list()?
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect()
    };
    let listed =
        |set: &pyset::StrSet| Golden::List(set.iter().map(|s| Golden::Str(s.to_owned())).collect());
    let mut report = Report::new();
    for call in &Case::load("settings/sources/pyset/set_order")?.calls {
        let items = strings(call.arg("items")?)?;
        let other = strings(call.arg("other")?)?;
        let first = pyset::StrSet::from_items(items.iter().map(String::as_str));
        let second = pyset::StrSet::from_items(other.iter().map(String::as_str));
        report.add(call.compare_result(Golden::map([
            ("items", listed(&first)),
            ("other", listed(&second)),
            ("both", listed(&first.intersection(&second))),
        ])));
    }
    report.finish();
    Ok(())
}
