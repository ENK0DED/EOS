//! The descriptions of `parity/picklecodec.py`: the pickle values built from them and
//! the descriptions of values, with the identity of their objects.

#![allow(dead_code)]

use std::collections::HashMap;
use std::rc::Rc;

use eos_database::pickle::{
    DateTimeForm, DateTimeObj, DeltaObj, EnumObj, Global, PyInt, PyStr, Value, ZoneObj,
};
use eos_parity::{Error, Map, Value as Golden};
use num_bigint::BigInt;

pub fn err(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

fn ints(desc: &Golden) -> Result<Vec<i64>, Error> {
    desc.as_list()?.iter().map(Golden::as_i64).collect()
}

fn class_of(desc: &Golden) -> Result<Rc<Global>, Error> {
    let parts = desc.as_list()?;
    let [module, name] = parts else {
        return Err(err("a class is [module, name]"));
    };
    Ok(Global::new(module.as_str()?, name.as_str()?))
}

/// A place of a list or dict that refers to a tuple still being built.
enum Fixup {
    List(Value, usize, i64),
    Dict(Value, usize, i64),
}

struct Decoder {
    objects: HashMap<i64, Value>,
    fixups: Vec<Fixup>,
}

/// Builds the pickle value of a description.
pub fn decode(desc: &Golden) -> Result<Value, Error> {
    let mut decoder = Decoder {
        objects: HashMap::new(),
        fixups: Vec::new(),
    };
    let value = decoder.build(desc)?;
    for fixup in std::mem::take(&mut decoder.fixups) {
        match fixup {
            Fixup::List(Value::List(list), index, number) => {
                list.items.borrow_mut()[index] = decoder.objects[&number].clone();
            }
            Fixup::Dict(Value::Dict(dict), index, number) => {
                dict.items.borrow_mut()[index].1 = decoder.objects[&number].clone();
            }
            _ => return Err(err("bad fixup")),
        }
    }
    Ok(value)
}

impl Decoder {
    fn reference(&self, desc: &Golden) -> Result<Option<Result<Value, i64>>, Error> {
        let Golden::Map(map) = desc else {
            return Ok(None);
        };
        let Some(number) = map.get("ref") else {
            return Ok(None);
        };
        let number = number.as_i64()?;
        Ok(Some(self.objects.get(&number).cloned().ok_or(number)))
    }

    fn build(&mut self, desc: &Golden) -> Result<Value, Error> {
        match desc {
            Golden::Null => return Ok(Value::None),
            Golden::Bool(b) => return Ok(Value::Bool(*b)),
            Golden::Int(i) => return Ok(Value::int(*i)),
            Golden::Float(x) => return Ok(Value::Float(*x)),
            _ => {}
        }
        if let Some(found) = self.reference(desc)? {
            return found.map_err(|number| err(format!("ref {number} before its object")));
        }
        let kind = desc.get("t")?.as_str()?;
        match kind {
            "int" => {
                let big: BigInt = desc
                    .get("big")?
                    .as_str()?
                    .parse()
                    .map_err(|_| err("bad big int"))?;
                return Ok(Value::Int(PyInt::Big(big)));
            }
            "global" => {
                return Ok(Value::Global(Global::new(
                    desc.get("module")?.as_str()?,
                    desc.get("name")?.as_str()?,
                )));
            }
            _ => {}
        }
        let map = desc.as_map()?;
        let Some(number) = map.get("id") else {
            if kind == "tuple" {
                return Ok(Value::tuple(Vec::new()));
            }
            return Err(err(format!("no id: {}", desc.describe())));
        };
        let number = number.as_i64()?;
        if kind == "list" || kind == "dict" {
            let container = if kind == "list" {
                Value::list(Vec::new())
            } else {
                Value::dict(Vec::new())
            };
            self.objects.insert(number, container.clone());
            for (index, item) in desc.get("items")?.as_list()?.iter().enumerate() {
                match &container {
                    Value::List(list) => {
                        let value = self.item(item, || Fixup::List(container.clone(), index, 0))?;
                        list.items.borrow_mut().push(value);
                    }
                    Value::Dict(dict) => {
                        let [key, value] = item.as_list()? else {
                            return Err(err("a dict item is [key, value]"));
                        };
                        let key = self.build(key)?;
                        let value =
                            self.item(value, || Fixup::Dict(container.clone(), index, 0))?;
                        dict.items.borrow_mut().push((key, value));
                    }
                    _ => unreachable!(),
                }
            }
            return Ok(container);
        }
        let value = self.make(desc, map, kind)?;
        self.objects.insert(number, value.clone());
        Ok(value)
    }

    /// An item of a container: a reference to a tuple that is still being built is
    /// filled in at the end.
    fn item(&mut self, desc: &Golden, fixup: impl Fn() -> Fixup) -> Result<Value, Error> {
        if let Some(Err(number)) = self.reference(desc)? {
            self.fixups.push(match fixup() {
                Fixup::List(c, i, _) => Fixup::List(c, i, number),
                Fixup::Dict(c, i, _) => Fixup::Dict(c, i, number),
            });
            return Ok(Value::None);
        }
        self.build(desc)
    }

    fn make(&mut self, desc: &Golden, map: &Map, kind: &str) -> Result<Value, Error> {
        Ok(match kind {
            "str" => Value::Str(Rc::new(PyStr {
                text: desc.get("v")?.as_str()?.to_owned(),
                interned: desc.get("interned")?.as_bool()?,
            })),
            "bytes" => Value::bytes(desc.get("v")?.as_bytes()?),
            "tuple" => {
                let mut items = Vec::new();
                for item in desc.get("items")?.as_list()? {
                    items.push(self.build(item)?);
                }
                Value::tuple(items)
            }
            "datetime" => {
                let class = class_of(desc.get("class")?)?;
                let form = if class.module == "datetime" {
                    DateTimeForm::Stdlib
                } else {
                    DateTimeForm::Pendulum
                };
                let fields = ints(desc.get("fields")?)?;
                let fields: [i64; 7] = fields.try_into().map_err(|_| err("7 fields"))?;
                Value::DateTime(Rc::new(DateTimeObj {
                    class,
                    form,
                    fields,
                    fold: u8::try_from(desc.get("fold")?.as_i64()?).map_err(|_| err("fold"))?,
                    tz: self.build(desc.get("tz")?)?,
                }))
            }
            "delta" => {
                let dsu = ints(desc.get("dsu")?)?;
                Value::Delta(Rc::new(DeltaObj {
                    class: class_of(desc.get("class")?)?,
                    days: dsu[0],
                    seconds: dsu[1],
                    microseconds: dsu[2],
                }))
            }
            "zone" => Value::Zone(Rc::new(ZoneObj::Key {
                class: class_of(desc.get("class")?)?,
                key: Value::interned(desc.get("key")?.as_str()?),
                from_cache: Value::int(desc.get("from_cache")?.as_i64()?),
            })),
            "fixed" => Value::Zone(Rc::new(ZoneObj::Fixed {
                offset: self.build(desc.get("offset")?)?,
                name: self.build(desc.get("name")?)?,
                utcoffset: self.build(desc.get("utcoffset")?)?,
            })),
            "stdzone" => {
                let dsu = ints(desc.get("dsu")?)?;
                let name = match map.get("name") {
                    Some(name) => Some(self.build(name)?),
                    None => None,
                };
                Value::Zone(Rc::new(ZoneObj::Std {
                    offset: Value::Delta(Rc::new(DeltaObj {
                        class: Global::new("datetime", "timedelta"),
                        days: dsu[0],
                        seconds: dsu[1],
                        microseconds: dsu[2],
                    })),
                    name,
                }))
            }
            "float64" => Value::Float64(Rc::new(desc.get("v")?.as_f64()?)),
            "enum" => Value::Enum(Rc::new(EnumObj {
                class: class_of(desc.get("class")?)?,
                value: self.build(desc.get("value")?)?,
            })),
            other => return Err(err(format!("unknown description {other}"))),
        })
    }
}

/// What the description numbers an object by: its address, or the value of an object
/// CPython keeps once per value.
#[derive(Hash, PartialEq, Eq)]
enum Identity {
    Address(usize),
    Text(String),
    SmallBytes(Vec<u8>),
}

fn is_shared_text(text: &str) -> bool {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (None, _) => true,
        (Some(c), None) => u32::from(c) < 256,
        _ => false,
    }
}

fn address<T>(rc: &Rc<T>) -> Identity {
    Identity::Address(Rc::as_ptr(rc) as *const () as usize)
}

struct Describer {
    ids: HashMap<Identity, i64>,
}

/// Returns the description of a value (as `describe` of `parity/picklecodec.py` gives it
/// for the objects `pickle.loads` builds).
pub fn describe(value: &Value) -> Golden {
    Describer {
        ids: HashMap::new(),
    }
    .node(value)
}

fn class_node(class: &Global) -> Golden {
    Golden::List(vec![
        Golden::Str(class.module.clone()),
        Golden::Str(class.name.clone()),
    ])
}

fn int_node(value: &PyInt) -> Golden {
    match value {
        PyInt::Small(i) => Golden::Int(*i),
        PyInt::Big(b) => match i64::try_from(b) {
            Ok(i) => Golden::Int(i),
            Err(_) => Golden::map([
                ("t", Golden::Str("int".into())),
                ("big", Golden::Str(b.to_string())),
            ]),
        },
    }
}

impl Describer {
    fn identity(value: &Value) -> Option<Identity> {
        Some(match value {
            Value::Str(s) if is_shared_text(&s.text) => Identity::Text(s.text.clone()),
            Value::Str(s) => address(s),
            Value::Bytes(b) if b.len() <= 1 => Identity::SmallBytes(b.as_ref().clone()),
            Value::Bytes(b) => address(b),
            Value::Tuple(t) if t.items.is_empty() => return None,
            Value::Tuple(t) => address(t),
            Value::List(l) => address(l),
            Value::Dict(d) => address(d),
            Value::DateTime(d) => address(d),
            Value::Delta(d) => address(d),
            Value::Zone(z) => address(z),
            Value::Float64(x) => address(x),
            Value::Enum(e) => address(e),
            _ => return None,
        })
    }

    fn node(&mut self, value: &Value) -> Golden {
        match value {
            Value::None => return Golden::Null,
            Value::Bool(b) => return Golden::Bool(*b),
            Value::Int(i) => return int_node(i),
            Value::Float(x) => return Golden::Float(*x),
            Value::Global(g) => {
                return Golden::map([
                    ("t", Golden::Str("global".into())),
                    ("module", Golden::Str(g.module.clone())),
                    ("name", Golden::Str(g.name.clone())),
                ]);
            }
            Value::Tuple(t) if t.items.is_empty() => {
                return Golden::map([
                    ("t", Golden::Str("tuple".into())),
                    ("items", Golden::List(Vec::new())),
                ]);
            }
            Value::Method(_) | Value::Dtype(_) => {
                return Golden::Str(format!("no description of {value:?}"));
            }
            _ => {}
        }
        let identity = Self::identity(value).expect("an object");
        if let Some(&number) = self.ids.get(&identity) {
            return Golden::map([("ref", Golden::Int(number))]);
        }
        let number = self.ids.len() as i64;
        self.ids.insert(identity, number);
        let mut entries: Vec<(&str, Golden)> = match value {
            Value::Str(s) => vec![
                ("t", Golden::Str("str".into())),
                ("v", Golden::Str(s.text.clone())),
                ("interned", Golden::Bool(s.interned)),
            ],
            Value::Bytes(b) => vec![
                ("t", Golden::Str("bytes".into())),
                ("v", Golden::Bytes(b.as_ref().clone())),
            ],
            Value::Tuple(t) => vec![
                ("t", Golden::Str("tuple".into())),
                (
                    "items",
                    Golden::List(t.items.iter().map(|i| self.node(i)).collect()),
                ),
            ],
            Value::List(l) => {
                let items = l.items.borrow().clone();
                vec![
                    ("t", Golden::Str("list".into())),
                    (
                        "items",
                        Golden::List(items.iter().map(|i| self.node(i)).collect()),
                    ),
                ]
            }
            Value::Dict(d) => {
                let items = d.items.borrow().clone();
                vec![
                    ("t", Golden::Str("dict".into())),
                    (
                        "items",
                        Golden::List(
                            items
                                .iter()
                                .map(|(k, v)| Golden::List(vec![self.node(k), self.node(v)]))
                                .collect(),
                        ),
                    ),
                ]
            }
            Value::DateTime(d) => vec![
                ("t", Golden::Str("datetime".into())),
                ("class", class_node(&d.class)),
                ("fields", Golden::list(d.fields)),
                ("fold", Golden::Int(i64::from(d.fold))),
                ("tz", self.node(&d.tz)),
            ],
            Value::Delta(d) => vec![
                ("t", Golden::Str("delta".into())),
                ("class", class_node(&d.class)),
                ("dsu", Golden::list([d.days, d.seconds, d.microseconds])),
            ],
            Value::Zone(z) => match z.as_ref() {
                ZoneObj::Key {
                    class,
                    key,
                    from_cache,
                } => vec![
                    ("t", Golden::Str("zone".into())),
                    ("class", class_node(class)),
                    ("key", Golden::Str(key.as_str().unwrap_or("?").to_owned())),
                    (
                        "from_cache",
                        match from_cache {
                            Value::Int(i) => int_node(i),
                            Value::Bool(b) => Golden::Int(i64::from(*b)),
                            _ => Golden::Null,
                        },
                    ),
                ],
                ZoneObj::Fixed {
                    offset,
                    name,
                    utcoffset,
                } => vec![
                    ("t", Golden::Str("fixed".into())),
                    ("offset", self.node(offset)),
                    ("name", self.node(name)),
                    ("utcoffset", self.node(utcoffset)),
                ],
                ZoneObj::Std { offset, name } => {
                    let Value::Delta(delta) = offset else {
                        panic!("a timezone offset is a timedelta");
                    };
                    let mut entries = vec![
                        ("t", Golden::Str("stdzone".into())),
                        (
                            "dsu",
                            Golden::list([delta.days, delta.seconds, delta.microseconds]),
                        ),
                    ];
                    if let Some(name) = name {
                        entries.push(("name", self.node(name)));
                    }
                    entries
                }
            },
            Value::Float64(x) => vec![
                ("t", Golden::Str("float64".into())),
                ("v", Golden::Float(**x)),
            ],
            Value::Enum(e) => vec![
                ("t", Golden::Str("enum".into())),
                ("class", class_node(&e.class)),
                ("value", self.node(&e.value)),
            ],
            _ => unreachable!(),
        };
        entries.push(("id", Golden::Int(number)));
        Golden::map(entries)
    }
}
