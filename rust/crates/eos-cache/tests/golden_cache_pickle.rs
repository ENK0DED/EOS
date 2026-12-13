//! Replays the golden cases of `_get_func_code_hash` and of `pickle` as `cache_in_file`
//! uses it (`parity/targets/corecache.py`, `run_func_code_hash` and `run_pickle`).

use eos_cache::digest::{Code, CodeValue, FuncDescription, func_code_hash};
use eos_cache::pickle::{Limits, MAX_LOAD_DEPTH, dumps, loads, loads_with};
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
        // The recorder calls `_get_func_code_hash` with ten frames active (as
        // `run_digest_recursion` records); these functions are far from the limit.
        let hash = func_code_hash(&func, 10).map_err(|e| bad(e.message))?;
        report.add(call.compare_result_entry("hash", hash));
    }
    report.finish();
    Ok(())
}

/// `depth` tuples around the int 1, built without recursion.
fn nested_tuples(depth: usize) -> CodeValue {
    let mut value = CodeValue::Repr("1".to_owned());
    for _ in 0..depth {
        value = CodeValue::Tuple(vec![value]);
    }
    value
}

#[test]
fn func_code_hash_raises_at_the_recursion_limit() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/digest/run_digest_recursion")?.calls {
        let result = call.result().ok_or_else(|| bad("no result"))?;
        let frames =
            usize::try_from(result.get("frames")?.as_i64()?).map_err(|e| bad(e.to_string()))?;
        let depth =
            usize::try_from(result.get("depth")?.as_i64()?).map_err(|e| bad(e.to_string()))?;
        let mut func = description(result.get("description")?)?;
        func.defaults = Some(vec![nested_tuples(depth)]);
        call.skip_result_entry("frames", "an input of the port");
        call.skip_result_entry("depth", "an input of the port");
        call.skip_result_entry("description", "the input of the port, read from Python");
        match func_code_hash(&func, frames) {
            Ok(hash) => report.add(call.compare_result_entry("hash", hash)),
            Err(error) => {
                assert_eq!(error.class, "RecursionError");
                report.add(call.compare_result_entry("error", error.message));
            }
        }
    }
    report.finish();
    Ok(())
}

/// Defaults nested far past the limit raise and drop on a 2 MiB stack.
#[test]
fn deep_defaults_need_no_stack() -> Result<(), Error> {
    let worker = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| -> Result<(), String> {
            let mut dict = CodeValue::Repr("1".to_owned());
            for _ in 0..100_000 {
                dict = CodeValue::Dict(vec![("'k'".to_owned(), dict)]);
            }
            let func = FuncDescription {
                defaults: Some(vec![nested_tuples(100_000)]),
                kwdefaults: Some(vec![("'k'".to_owned(), dict)]),
                ..FuncDescription::default()
            };
            let error = func_code_hash(&func, 0).err().ok_or("no error")?;
            drop(func);
            (error.class == "RecursionError")
                .then_some(())
                .ok_or(error.message)
        })
        .map_err(|e| bad(e.to_string()))?;
    worker
        .join()
        .map_err(|_| bad("thread panicked"))?
        .map_err(bad)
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

/// The bytes of one object in the budget of `loads_with`.
const V: u64 = std::mem::size_of::<eos_pydantic::value::Value>() as u64;

fn within(data: &[u8], max_size: u64, max_depth: u64) -> Result<(), String> {
    loads_with(
        data,
        Limits {
            max_size,
            max_depth,
        },
    )
    .map(drop)
    .map_err(|e| format!("{}: {}", e.class, e.message))
}

/// Ten references to one memoized 200-byte object build ten copies (Python shares one):
/// every copy counts before it is made, so the budget is exactly the ten copies and the
/// list, and one byte less refuses.
#[test]
fn every_copy_of_a_shared_object_counts() {
    let mut data = vec![0x80, 4, b']', b'(', b'C', 200];
    data.extend([b'x'; 200]);
    data.push(0x94);
    for _ in 0..9 {
        data.extend([b'h', 0]);
    }
    data.extend(*b"e.");
    let total = 10 * (V + 200) + V;
    assert_eq!(within(&data, total, 100), Ok(()));
    let refused = within(&data, total - 1, 100).expect_err("over the budget");
    assert!(
        refused.starts_with("Unported: a pickle that builds more than"),
        "{refused}"
    );
}

/// A key is built when it is set and copied into its dict: both count, and its depth
/// counts for the dict's.
#[test]
fn keys_count_for_size_and_depth() {
    // {b'x' * 200: None}
    let mut data = vec![0x80, 4, b'}', b'(', b'C', 200];
    data.extend([b'x'; 200]);
    data.extend(*b"Nu.");
    let total = 2 * (V + 200) + V + V;
    assert_eq!(within(&data, total, 100), Ok(()));
    assert!(within(&data, total - 1, 100).is_err());
    // {(((((1,),),),),): None}: the key is 6 levels deep, the dict 7.
    let mut data = vec![0x80, 4, b'}', b'(', b'K', 1];
    data.extend([0x85; 5]);
    data.extend(*b"Nu.");
    assert_eq!(within(&data, 1 << 20, 7), Ok(()));
    let refused = within(&data, 1 << 20, 6).expect_err("too deep");
    assert_eq!(
        refused,
        "Unported: a pickle nested deeper than 6 levels is not ported"
    );
    // frozenset({(((((1,),),),),)}): the same for a set item.
    let mut data = vec![0x80, 4, b'(', b'K', 1];
    data.extend([0x85; 5]);
    data.extend([0x91, b'.']);
    assert_eq!(within(&data, 1 << 20, 7), Ok(()));
    assert!(within(&data, 1 << 20, 6).is_err());
}

/// Keys and set items nested almost as deep as the limit load on a 2 MiB stack, and an
/// unhashable item at their bottom raises `TypeError` as in Python.
#[test]
fn deep_keys_need_no_stack() -> Result<(), Error> {
    let worker = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| -> Result<(), String> {
            let levels = usize::try_from(MAX_LOAD_DEPTH).unwrap_or(0) - 10;
            let key = |bottom: &[u8]| {
                let mut data = vec![0x80, 4, b'}', b'('];
                data.extend(bottom);
                data.extend(std::iter::repeat_n(0x85, levels));
                data.extend(*b"Nu.");
                data
            };
            loads(&key(&[b'K', 1])).map(drop).map_err(|e| e.message)?;
            let unhashable = loads(&key(b"]")).err().ok_or("no error")?;
            if (unhashable.class, unhashable.message.as_str())
                != ("TypeError", "unhashable type: 'list'")
            {
                return Err(unhashable.message);
            }
            let mut data = vec![0x80, 4, b'(', b'K', 1];
            data.extend(std::iter::repeat_n(0x85, levels));
            data.extend([0x91, b'.']);
            loads(&data).map(drop).map_err(|e| e.message)
        })
        .map_err(|e| bad(e.to_string()))?;
    worker
        .join()
        .map_err(|_| bad("thread panicked"))?
        .map_err(bad)
}

/// A length of eight `FF` bytes in `FRAME`, `BINUNICODE8` or `BINBYTES8` is refused
/// with an error, before anything of that size is read or allocated.
#[test]
fn huge_lengths_are_refused() {
    for opcode in [0x95_u8, 0x8d, 0x8e] {
        let mut data = vec![0x80, 0x04, opcode];
        data.extend([0xff; 8]);
        data.extend(b"abc.");
        assert!(loads(&data).is_err(), "opcode {opcode:#x}");
    }
}

/// `N0` 600,000 times and `N.`: 1.2 MB that Python reads as `None`, each `None` but the
/// last discarded at once. A discarded node is freed, so the load runs in a child process
/// limited to 64 MiB of address space (keeping the nodes took 109 MB); the parser state
/// counts against the budget, so a budget of 256 bytes refuses it.
#[test]
fn discarded_nodes_are_freed() {
    let mut data = b"N0".repeat(600_000);
    data.extend(*b"N.");
    if std::env::var_os("EOS_PICKLE_CHILD").is_some() {
        assert!(matches!(loads(&data), Ok(eos_pydantic::value::Value::None)));
        return;
    }
    let refused = within(&data, 256, 100).expect_err("over the budget");
    assert!(
        refused.starts_with("Unported: a pickle whose parsing takes more than 256 bytes"),
        "{refused}"
    );
    let exe = std::env::current_exe().expect("the test binary");
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg("ulimit -v 65536 && exec \"$0\" --exact discarded_nodes_are_freed --test-threads=1")
        .arg(exe)
        .env("EOS_PICKLE_CHILD", "1")
        .status()
        .expect("sh");
    assert!(status.success(), "the load under 64 MiB: {status}");
}
