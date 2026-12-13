//! Replays the golden cases of `_get_func_code_hash` and of `pickle` as `cache_in_file`
//! uses it (`parity/targets/corecache.py`, `run_func_code_hash` and `run_pickle`).

use eos_cache::digest::{Code, CodeValue, FuncDescription, func_code_hash};
use eos_cache::pickle::{dumps, loads};
use eos_parity::{Case, Error, Report, Value};
use eos_pydantic::value::{Dict, Int, Value as Py, py_set};
use num_bigint::BigInt;

fn bad(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>, Error> {
    (0..text.len())
        .step_by(2)
        .map(|i| {
            text.get(i..i + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| bad(format!("bad hex {text}")))
        })
        .collect()
}

// ------------------------------------------------------------------------------ digest

fn code(value: &Value) -> Result<Code, Error> {
    Ok(Code {
        co_code: unhex(value.get("code")?.as_str()?)?,
        co_names: value
            .get("names")?
            .as_list()?
            .iter()
            .map(|name| name.as_str().map(str::to_owned))
            .collect::<Result<_, _>>()?,
        co_consts: values(value.get("consts")?)?,
    })
}

fn values(value: &Value) -> Result<Vec<CodeValue>, Error> {
    value.as_list()?.iter().map(code_value).collect()
}

fn pairs(value: &Value) -> Result<Vec<(String, CodeValue)>, Error> {
    value
        .as_list()?
        .iter()
        .map(|pair| {
            let pair = pair.as_list()?;
            match pair {
                [key, item] => Ok((key.as_str()?.to_owned(), code_value(item)?)),
                _ => Err(bad("a pair")),
            }
        })
        .collect()
}

/// The description the recorder writes (`_describe_value`), back to a [`CodeValue`].
fn code_value(value: &Value) -> Result<CodeValue, Error> {
    let map = value.as_map()?;
    let (tag, arg) = map.iter().next().ok_or_else(|| bad("an empty value"))?;
    Ok(match tag.as_str() {
        "code" => CodeValue::Code(code(arg)?),
        "function" => match arg.as_list()? {
            [module, qualname, body] => CodeValue::Function {
                module: module.as_str()?.to_owned(),
                qualname: qualname.as_str()?.to_owned(),
                code: code(body)?,
            },
            _ => return Err(bad("a function")),
        },
        "set" => CodeValue::Set(
            arg.as_list()?
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Result<_, _>>()?,
        ),
        "tuple" => CodeValue::Tuple(values(arg)?),
        "dict" => CodeValue::Dict(pairs(arg)?),
        "repr" => CodeValue::Repr(arg.as_str()?.to_owned()),
        other => return Err(bad(format!("unknown tag {other}"))),
    })
}

fn description(value: &Value) -> Result<FuncDescription, Error> {
    let optional = |key: &str| -> Result<Option<&Value>, Error> {
        let item = value.get(key)?;
        Ok((*item != Value::Null).then_some(item))
    };
    Ok(FuncDescription {
        module: value.get("module")?.as_str()?.to_owned(),
        qualname: value.get("qualname")?.as_str()?.to_owned(),
        defaults: optional("defaults")?.map(values).transpose()?,
        kwdefaults: optional("kwdefaults")?.map(pairs).transpose()?,
        closure: value
            .get("closure")?
            .as_list()?
            .iter()
            .map(|cell| (*cell != Value::Null).then(|| code_value(cell)).transpose())
            .collect::<Result<_, _>>()?,
        code: code(value.get("code")?)?,
    })
}

#[test]
fn func_code_hash_of_python_functions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/digest/run_func_code_hash")?.calls {
        let result = call.result().ok_or_else(|| bad("no result"))?;
        let func = description(result.get("description")?)?;
        call.skip_result_entry("description", "the input of the port, read from Python");
        report.add(call.compare_result_entry("hash", func_code_hash(&func)));
    }
    report.finish();
    Ok(())
}

// ------------------------------------------------------------------------------ pickle

fn int(value: i64) -> Py {
    Py::Int(Int::from(value))
}

fn list_of(spec: &Value) -> Result<Vec<Py>, Error> {
    spec.as_list()?.iter().map(build).collect()
}

/// `_build` of the recorder.
fn build(spec: &Value) -> Result<Py, Error> {
    Ok(match spec {
        Value::Null => Py::None,
        Value::Bool(b) => Py::Bool(*b),
        Value::Int(i) => int(*i),
        Value::Float(f) => Py::Float(*f),
        Value::Str(s) => Py::Str(s.clone()),
        Value::List(_) => Py::List(list_of(spec)?),
        Value::Map(map) => {
            let (tag, arg) = map.iter().next().ok_or_else(|| bad("an empty spec"))?;
            let count = || -> Result<usize, Error> {
                match arg {
                    Value::List(items) => items.get(1).ok_or_else(|| bad("a count"))?.as_usize(),
                    _ => arg.as_usize(),
                }
            };
            let first = || -> Result<&Value, Error> {
                arg.as_list()?.first().ok_or_else(|| bad("an item"))
            };
            match tag.as_str() {
                "int" => Py::Int(Int::from_big(
                    arg.as_str()?
                        .parse::<BigInt>()
                        .map_err(|e| bad(e.to_string()))?,
                )),
                "bytes" => Py::Bytes(unhex(arg.as_str()?)?),
                "tuple" => Py::Tuple(list_of(arg)?),
                "list" => Py::List(list_of(arg)?),
                "set" => Py::Set(py_set(list_of(arg)?)),
                "frozenset" => Py::FrozenSet(py_set(list_of(arg)?)),
                "dict" => {
                    let mut dict = Dict::new();
                    for pair in arg.as_list()? {
                        match pair.as_list()? {
                            [key, value] => dict.insert(build(key)?, build(value)?),
                            _ => return Err(bad("a pair")),
                        }
                    }
                    Py::Dict(dict)
                }
                "range" => Py::List(
                    (0..count()?)
                        .map(|i| int(i64::try_from(i).unwrap_or(i64::MAX)))
                        .collect(),
                ),
                "strs" => {
                    let prefix = first()?.as_str()?;
                    Py::List(
                        (0..count()?)
                            .map(|i| Py::Str(format!("{prefix}{i}")))
                            .collect(),
                    )
                }
                "text" => Py::Str(first()?.as_str()?.repeat(count()?)),
                "records" => {
                    let mut dict = Dict::new();
                    for i in 0..count()? {
                        let n = i64::try_from(i).unwrap_or(i64::MAX);
                        #[allow(clippy::cast_precision_loss, reason = "small counts")]
                        let float = n as f64;
                        dict.insert(
                            Py::Str(i.to_string()),
                            Py::List(vec![int(n), Py::Float(float)]),
                        );
                    }
                    Py::Dict(dict)
                }
                "nest" => nest(first()?.as_str()?, count()?),
                "shared" => Py::List(vec![build(first()?)?; count()?]),
                other => return Err(bad(format!("unknown tag {other}"))),
            }
        }
        other => return Err(bad(format!("cannot build {other:?}"))),
    })
}

fn nest(kind: &str, levels: usize) -> Py {
    let mut value = int(1);
    for _ in 0..levels {
        value = match kind {
            "list" => Py::List(vec![value]),
            "tuple" => Py::Tuple(vec![value]),
            _ => {
                let mut dict = Dict::new();
                dict.insert(int(1), value);
                Py::Dict(dict)
            }
        };
    }
    value
}

fn raises(error: &eos_coremodel::error::PyError) -> Value {
    Value::map([(
        "raises",
        Value::List(vec![
            Value::from(error.class),
            Value::from(error.message.as_str()),
        ]),
    )])
}

fn pickled(data: &[u8]) -> Vec<(&'static str, Value)> {
    let digest = eos_cache::digest::sha256_hex(data);
    let mut out = vec![
        (
            "len",
            Value::Int(i64::try_from(data.len()).unwrap_or(i64::MAX)),
        ),
        ("sha256", Value::from(digest.as_str())),
    ];
    if data.len() <= 4096 {
        out.push(("hex", Value::from(hex(data).as_str())));
    }
    out
}

/// Loads that raise `Unported`: objects other than the types `cache_in_file` stores,
/// a lone surrogate (no Rust `str`), recursion, and opcodes on the wrong container.
const NOT_PORTED: [&str; 8] = [
    "setitem to a list",
    "additems to a list",
    "unicode lone surrogate",
    "global",
    "reduce",
    "bytearray8",
    "protocol 0 text int",
    "a recursive list",
];

#[test]
fn pickle_like_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/pickle/run_pickle")?.calls {
        let op = call.arg("op")?.as_str()?;
        let arg = call.arg("arg")?;
        match op {
            "loads" => {
                let data = unhex(arg.as_str()?)?;
                let loaded = loads(&data);
                if NOT_PORTED.contains(&call.label.as_str()) {
                    let error = loaded
                        .err()
                        .ok_or_else(|| bad(format!("{} did not raise", call.label)))?;
                    assert_eq!(error.class, "Unported", "{}: {}", call.label, error.message);
                    call.skip("not ported, raises Unported (see rust/PORTING.md)");
                    continue;
                }
                let actual = match loaded {
                    Ok(value) => Value::map([("repr", Value::from(value.repr().as_str()))]),
                    Err(error) => raises(&error),
                };
                report.add(call.compare_result(actual));
            }
            "dumps" => {
                let value = build(arg)?;
                let actual = match dumps(&value) {
                    Ok(data) => {
                        let back = loads(&data).map_err(|e| bad(e.message))?;
                        assert_eq!(back.repr(), value.repr(), "{}: loads(dumps(v))", call.label);
                        Value::map(pickled(&data))
                    }
                    Err(error) => raises(&error),
                };
                report.add(call.compare_result(actual));
            }
            _ => {
                // A value with shared objects: Python writes BINGET for the second
                // occurrence, the port writes the object again. Its pickle loads to the
                // same value in the port.
                let value = build(arg)?;
                let expected = call.result().ok_or_else(|| bad("no result"))?;
                let python = unhex(expected.get("hex")?.as_str()?)?;
                let loaded = loads(&python).map_err(|e| bad(e.message))?;
                report.add(call.compare_result_entry("repr", loaded.repr().as_str()));
                assert_eq!(loaded.repr(), value.repr(), "{}", call.label);
                let ours = dumps(&value).map_err(|e| bad(e.message))?;
                assert_eq!(
                    loads(&ours).map_err(|e| bad(e.message))?.repr(),
                    value.repr()
                );
                for key in ["len", "sha256", "hex"] {
                    call.skip_result_entry(key, "Python memoizes the shared object");
                }
            }
        }
    }
    report.finish();
    Ok(())
}

/// Nesting at and past the limit of a call from plain Python code (4999 lists, 9999
/// tuples), and loads of deep pickles, on a 2 MiB stack: no recursion.
#[test]
fn deep_pickles_need_no_stack() -> Result<(), Error> {
    let worker = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| -> Result<(), String> {
            let check = |kind: &str, ok: usize| -> Result<(), String> {
                let data = dumps(&nest(kind, ok)).map_err(|e| e.message)?;
                let back = loads(&data).map_err(|e| e.message)?;
                drop(back);
                let past = dumps(&nest(kind, ok + 1)).err().ok_or("no error")?;
                (past.class == "RecursionError")
                    .then_some(())
                    .ok_or_else(|| past.message.clone())
            };
            check("list", 4999)?;
            check("tuple", 9999)?;
            check("dict", 4999)?;
            // 25,000 nested lists by hand: EMPTY_LIST and APPEND.
            let mut data = vec![0x80, 4];
            data.extend(std::iter::repeat_n(b']', 25_000));
            data.extend(std::iter::repeat_n(b'a', 24_999));
            data.push(b'.');
            let deep = loads(&data).err().ok_or("no error")?;
            (deep.class == "Unported")
                .then_some(())
                .ok_or_else(|| deep.message.clone())?;
            let mut data = vec![0x80, 4];
            data.extend(std::iter::repeat_n(b']', 15_000));
            data.extend(std::iter::repeat_n(b'a', 14_999));
            data.push(b'.');
            loads(&data).map(drop).map_err(|e| e.message)
        })
        .map_err(|e| bad(e.to_string()))?;
    worker
        .join()
        .map_err(|_| bad("thread panicked"))?
        .map_err(bad)
}

/// Shared objects that expand to more than 2**24 objects raise instead of filling memory.
#[test]
fn shared_objects_that_explode_raise() {
    let mut data = vec![0x80, 4, b'N'];
    for _ in 0..64 {
        data.extend_from_slice(&[b'2', 0x86]);
    }
    data.push(b'.');
    let error = loads(&data).err();
    assert_eq!(error.map(|e| e.class), Some("Unported"));
}
