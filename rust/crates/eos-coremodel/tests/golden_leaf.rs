//! Replays the golden cases of `parity/targets/coremodelleaf.py`: `core/types.py`,
//! `core/decorators.py`, `utils/stringutil.py` and `utils/utils.py`.
//!
//! The values of these cases are in the plain golden form (lists as arrays, numpy arrays
//! and scalars as `$nd` / `$np`), not in the tagged form of the model cases.

use eos_coremodel::decorators::{ClassGet, ClassProperty};
use eos_coremodel::pyjson::{self, DumpsOptions, JsonDefault};
use eos_coremodel::stringutil::str2bool;
use eos_coremodel::types::{BOUNDARY_MODE, FILL_METHOD, RESAMPLE_METHOD};
use eos_coremodel::utils::{self, NumpyArray, NumpyScalar};
use eos_parity::{Alias, Array, Case, DType, Error, Report, Value as Golden};
use eos_pydantic::value::{Dict, Int, Value};

/// The value of a plain golden value.
fn value(golden: &Golden) -> Result<Value, Error> {
    Ok(match golden {
        Golden::Null => Value::None,
        Golden::Bool(b) => Value::Bool(*b),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::from(text.as_str()),
        Golden::Bytes(bytes) => Value::Bytes(bytes.clone()),
        Golden::List(items) => Value::List(items.iter().map(value).collect::<Result<_, _>>()?),
        Golden::Map(map) => {
            let mut pairs = Vec::new();
            for (key, item) in map.iter() {
                pairs.push((key.clone(), value(item)?));
            }
            Value::Dict(Dict::from_str_pairs(pairs))
        }
        Golden::Array(array) => NumpyArray {
            shape: array.shape().to_vec(),
            data: scalars(array)?,
        }
        .value(),
        Golden::NumpyScalar(array) => scalars(array)?[0].value(),
    })
}

/// The elements of an array in C order.
fn scalars(array: &Array) -> Result<Vec<NumpyScalar>, Error> {
    Ok(match array.dtype() {
        DType::F64 => array.to_f64()?.into_iter().map(NumpyScalar::F64).collect(),
        DType::F32 => array.to_f32()?.into_iter().map(NumpyScalar::F32).collect(),
        DType::I64 => array.to_i64()?.into_iter().map(NumpyScalar::I64).collect(),
        DType::I32 => array.to_i32()?.into_iter().map(NumpyScalar::I32).collect(),
        DType::I8 => array.to_i8()?.into_iter().map(NumpyScalar::I8).collect(),
        DType::U8 => array.to_u8()?.into_iter().map(NumpyScalar::U8).collect(),
        DType::U64 => array.to_u64()?.into_iter().map(NumpyScalar::U64).collect(),
        DType::Bool => array
            .to_bool()?
            .into_iter()
            .map(NumpyScalar::Bool)
            .collect(),
        other => panic!("no numpy scalar of dtype {other:?} in these cases"),
    })
}

/// The plain golden form of a value.
fn golden(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(b) => Golden::Bool(*b),
        Value::Int(Int::Small(int)) => Golden::Int(*int),
        Value::Float(float) => Golden::Float(*float),
        Value::Str(text) => Golden::Str(text.clone()),
        Value::List(items) => Golden::List(items.iter().map(golden).collect()),
        other => panic!("no plain golden form for {}", other.repr()),
    }
}

#[test]
fn str2bool_of_every_kind_of_value() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/leaf/str2bool")?.calls {
        report.add(call.compare_outcome(str2bool(&value(call.arg("value")?)?)));
    }
    report.finish();
    Ok(())
}

#[test]
fn literal_values_of_the_aliases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/leaf/literal_values")?.calls {
        let members: &[&str] = match call.arg("alias")?.as_str()? {
            "FillMethod" => &FILL_METHOD,
            "ResampleMethod" => &RESAMPLE_METHOD,
            "BoundaryMode" => &BOUNDARY_MODE,
            other => panic!("no alias {other}"),
        };
        report.add(call.compare_result(Golden::list(members.iter().copied())));
    }
    report.finish();
    Ok(())
}

/// `_Owner` and `_Child` of the recorder: the class attribute `base`.
struct Owner {
    base: i64,
}

fn doubled(owner: &Owner) -> i64 {
    owner.base * 2
}

#[test]
fn classproperty_through_class_instance_and_none() -> Result<(), Error> {
    let mut report = Report::new();
    let owner = Owner { base: 21 };
    let child = Owner { base: 5 };
    for call in &Case::load("coremodel/leaf/classproperty_get")?.calls {
        let defined = call.arg("defined")?.as_bool()?;
        let descriptor = ClassProperty::new(defined.then_some(doubled as fn(&Owner) -> i64));
        // An instance passes its class as the owner.
        let owner_cls = match call.arg("owner")?.as_str()? {
            "class" | "instance" => Some(&owner),
            "child" => Some(&child),
            _ => None,
        };
        let result = descriptor.get(owner_cls).map(|got| match got {
            ClassGet::Descriptor => Golden::from("descriptor"),
            ClassGet::Value(value) => Golden::Int(value),
        });
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn convert_numpy_of_arrays_scalars_and_others() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/leaf/convert_numpy")?.calls {
        let obj = value(call.arg("obj")?)?;
        let result = utils::convert_numpy(&obj)
            .map(|(converted, done)| Golden::List(vec![golden(&converted), Golden::Bool(done)]));
        // The "same" alias of the list case: an object it does not convert comes back
        // as the object itself, which a clone of a value stands for.
        // An object it does not convert comes back as the object itself (the list case
        // records it as one object); the port returns a clone, which no caller tells
        // apart: `NumpyEncoder.default` only hands it on to the encoder.
        for alias in &call.aliases().after {
            let Alias::Same { paths } = alias else {
                panic!("{}: an object, not a view", call.place());
            };
            assert_eq!(paths.len(), 2, "{}", call.place());
            assert_eq!(paths[0].argument(), Some("obj"), "{}", call.place());
            assert!(paths[1].is_result(), "{}", call.place());
            assert!(matches!(&result, Ok(Golden::List(items)) if items[1] == Golden::Bool(false)));
        }
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn dumps_with_the_numpy_encoder() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/leaf/dumps")?.calls {
        report.add(call.compare_outcome(utils::dumps(&value(call.arg("data")?)?)));
    }
    report.finish();
    Ok(())
}

/// `np.dtype(dtype).type(value)` of the arguments of a numpy case.
fn scalar_of(dtype: &str, value: &Golden) -> Result<NumpyScalar, Error> {
    let int = || value.as_i64();
    Ok(match dtype {
        "float64" => NumpyScalar::F64(value.as_f64()?),
        // A Python float to float32: rounded to the nearest.
        #[allow(clippy::cast_possible_truncation)]
        "float32" => NumpyScalar::F32(value.as_f64()? as f32),
        "int64" => NumpyScalar::I64(int()?),
        "int32" => NumpyScalar::I32(i32::try_from(int()?).expect("an int32")),
        "int8" => NumpyScalar::I8(i8::try_from(int()?).expect("an int8")),
        "uint8" => NumpyScalar::U8(u8::try_from(int()?).expect("a uint8")),
        "uint64" => NumpyScalar::U64(value.as_str()?.parse().expect("a uint64")),
        "bool" => NumpyScalar::Bool(value.as_bool()?),
        other => panic!("no dtype {other}"),
    })
}

/// `[str(scalar), repr(scalar)]`.
fn texts(scalar: NumpyScalar) -> Golden {
    Golden::list([Golden::from(scalar.text()), Golden::from(scalar.repr())])
}

#[test]
fn str_and_repr_of_numpy_scalars() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/leaf/numpy_text")?.calls {
        let scalar = scalar_of(call.arg("dtype")?.as_str()?, call.arg("value")?)?;
        report.add(call.compare_result(texts(scalar)));
    }
    for call in &Case::load("coremodel/leaf/numpy_text_each")?.calls {
        let Golden::Array(values) = call.arg("values")? else {
            panic!("an array of values");
        };
        let found: Vec<Golden> = scalars(values)?.into_iter().map(texts).collect();
        assert_eq!(found.len(), call.sweep_count()?);
        report.add(call.compare_result(Golden::List(found)));
    }
    report.finish();
    Ok(())
}

#[test]
fn numpy_scalars_in_json() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/leaf/numpy_json")?.calls {
        let scalar = scalar_of(call.arg("dtype")?.as_str()?, call.arg("value")?)?.value();
        let data = match call.arg("place")?.as_str()? {
            "top" => scalar,
            "value" => Value::Dict(Dict::from_str_pairs(vec![("k".to_owned(), scalar)])),
            _ => {
                let mut dict = Dict::new();
                dict.insert(scalar, Value::from(1));
                Value::Dict(dict)
            }
        };
        let text = match call.arg("encoder")?.as_str()? {
            "numpy" => utils::dumps(&data),
            _ => pyjson::dumps(
                &data,
                &DumpsOptions {
                    default: JsonDefault::Str,
                    ..DumpsOptions::default()
                },
            ),
        };
        report.add(call.compare_outcome(text));
    }
    report.finish();
    Ok(())
}

/// numpy compares its scalars through ufuncs (`np.int64(3) < "s"` raises numpy's
/// `UFuncTypeError: ufunc 'less' did not contain a loop with signature matching types ...`,
/// `'greater'` with the operands reversed), which the port does not have: sorting the keys
/// refuses them with the typed error `Unported` (no call site of EOS sorts numpy keys).
#[test]
fn sorting_numpy_keys_is_not_ported() {
    let mut dict = Dict::new();
    dict.insert(NumpyScalar::I64(3).value(), Value::from(1));
    dict.insert(Value::from(2), Value::from(2));
    let options = DumpsOptions {
        sort_keys: true,
        skipkeys: true,
        ..DumpsOptions::default()
    };
    let error = pyjson::dumps(&Value::Dict(dict), &options).expect_err("not ported");
    assert_eq!(error.class, "Unported");
    assert_eq!(
        error.message,
        "comparing int and numpy.int64 (numpy's comparisons)"
    );
}
