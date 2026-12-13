//! `cache_in_file` of `core/cache.py`: a function's result kept in a file of the
//! [`CacheFileStore`], with the state of its `key_context_hold`.
//!
//! Rust has no decorators with signatures and no bytecode: a [`CacheInFile`] is made for a
//! function from its [`Function`] description (name, qualified name, [`Signature`], code
//! hash; see [`crate::digest`]) and the options of the decorator ([`Options`]), and
//! [`CacheInFile::call`] is the wrapper: it takes the call arguments, the control
//! parameters the reference pops from the keyword arguments ([`Control`]) and the body of
//! the function.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use eos_coremodel::error::{PyError, PyResult};
use eos_pydantic::value::{Dict, Value};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::Input;
use eos_time::duration::Duration;

use crate::coreabc::Registry;
use crate::digest::sha256_hex;
use crate::filestore::{self, CacheFileStore, CreateOptions, Filter, Validity};
use crate::log::Level;
use crate::pickle;
use crate::pyfile::Data;

/// The state of one argument key: the context hash in use, when it was switched to and
/// the last held context hash.
pub type KeyContextState = (String, Option<DateTime>, Option<String>);

/// `_key_context_states` behind `_key_context_lock`.
#[derive(Debug, Default)]
pub struct KeyContextStates(pub Mutex<HashMap<String, KeyContextState>>);

/// `_key_context_states.clear()` under `_key_context_lock` (`CacheFileStore.clear(clear_all=True)`).
pub fn clear_key_context_states(registry: &Registry) {
    registry
        .class_vars::<KeyContextStates>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// The number of argument keys `key_context_hold` keeps a state for before it forgets all.
pub const KEY_CONTEXT_STATES_MAX: usize = 256;

// ------------------------------------------------------------------------------ signature

/// `inspect.Parameter.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    /// `POSITIONAL_ONLY` (before `/`).
    PositionalOnly,
    /// `POSITIONAL_OR_KEYWORD`.
    PositionalOrKeyword,
    /// `VAR_POSITIONAL` (`*args`).
    VarPositional,
    /// `KEYWORD_ONLY` (after `*`).
    KeywordOnly,
    /// `VAR_KEYWORD` (`**kwargs`).
    VarKeyword,
}

/// An `inspect.Parameter`: what `bind_partial` reads of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    /// `name`.
    pub name: String,
    /// `kind`.
    pub kind: ParamKind,
    /// Whether it has a default (`default is not Parameter.empty`).
    pub has_default: bool,
}

impl Parameter {
    /// A parameter.
    #[must_use]
    pub fn new(name: &str, kind: ParamKind, has_default: bool) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            has_default,
        }
    }
}

/// `inspect.signature(func)` (of the function a `functools.wraps` wrapper wraps).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signature(pub Vec<Parameter>);

fn find<'a>(kwargs: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    kwargs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// `Signature.bind_partial(*args, **kwargs).arguments` (`Signature._bind` with
/// `partial=True` of Python 3.13), as `(name, value)` in the order of the dict.
///
/// # Errors
///
/// The `TypeError` of `_bind` for arguments that do not fit.
pub fn bind_partial(
    signature: &Signature,
    args: &[Value],
    kwargs: &[(String, Value)],
) -> PyResult<Vec<(String, Value)>> {
    let mut kwargs: Vec<(String, Value)> = kwargs.to_vec();
    let mut arguments: Vec<(String, Value)> = Vec::new();
    let mut parameters = signature.0.iter().peekable();
    let mut parameters_ex: Option<&Parameter> = None;
    let mut arg_vals = args.iter();
    let mut pos_only_in_kwargs: Vec<&Parameter> = Vec::new();
    loop {
        let Some(arg_val) = arg_vals.next() else {
            let Some(param) = parameters.next() else {
                break;
            };
            if param.kind == ParamKind::VarPositional {
                break;
            }
            if find(&kwargs, &param.name).is_some() {
                if param.kind == ParamKind::PositionalOnly {
                    if !param.has_default {
                        return Err(PyError::type_error(format!(
                            "missing a required positional-only argument: {}",
                            eos_time::pystr::repr(&param.name)
                        )));
                    }
                    pos_only_in_kwargs.push(param);
                    continue;
                }
                parameters_ex = Some(param);
                break;
            }
            // VAR_KEYWORD, a default, or a required one (partial): all go on below.
            parameters_ex = Some(param);
            break;
        };
        let Some(param) = parameters.next() else {
            return Err(PyError::type_error("too many positional arguments"));
        };
        if matches!(param.kind, ParamKind::VarKeyword | ParamKind::KeywordOnly) {
            return Err(PyError::type_error("too many positional arguments"));
        }
        if param.kind == ParamKind::VarPositional {
            let mut values = vec![arg_val.clone()];
            values.extend(arg_vals.by_ref().cloned());
            arguments.push((param.name.clone(), Value::Tuple(values)));
            break;
        }
        if param.kind != ParamKind::PositionalOnly && find(&kwargs, &param.name).is_some() {
            return Err(PyError::type_error(format!(
                "multiple values for argument {}",
                eos_time::pystr::repr(&param.name)
            )));
        }
        arguments.push((param.name.clone(), arg_val.clone()));
    }
    let mut kwargs_param: Option<&Parameter> = None;
    for param in parameters_ex.into_iter().chain(parameters) {
        match param.kind {
            ParamKind::VarKeyword => kwargs_param = Some(param),
            ParamKind::VarPositional => {}
            _ => {
                if let Some(position) = kwargs.iter().position(|(key, _)| *key == param.name) {
                    let (_, value) = kwargs.remove(position);
                    arguments.push((param.name.clone(), value));
                }
            }
        }
    }
    if !kwargs.is_empty() {
        if let Some(param) = kwargs_param {
            arguments.push((
                param.name.clone(),
                Value::Dict(Dict::from_str_pairs(kwargs)),
            ));
        } else if !pos_only_in_kwargs.is_empty() {
            let names: Vec<&str> = pos_only_in_kwargs.iter().map(|p| p.name.as_str()).collect();
            return Err(PyError::type_error(format!(
                "got some positional-only arguments passed as keyword arguments: {}",
                eos_time::pystr::repr(&names.join(", "))
            )));
        } else {
            return Err(PyError::type_error(format!(
                "got an unexpected keyword argument {}",
                eos_time::pystr::repr(&kwargs[0].0)
            )));
        }
    }
    Ok(arguments)
}

/// `_cache_key_arguments`: the bound arguments without `ignore_params` (also in the
/// `**kwargs` dict), or `{"*args": args, **kwargs}` for arguments that do not fit.
///
/// # Errors
///
/// The errors of `dict()` of the `**kwargs` entry, which in the fallback holds what the
/// call passed under that name (`TypeError: 'int' object is not iterable`): the body is
/// not called.
pub fn cache_key_arguments(
    signature: &Signature,
    args: &[Value],
    kwargs: &[(String, Value)],
    ignore_params: &[String],
) -> PyResult<Dict> {
    let arguments = bind_partial(signature, args, kwargs).unwrap_or_else(|_| {
        let mut fallback = vec![("*args".to_owned(), Value::Tuple(args.to_vec()))];
        fallback.extend(kwargs.iter().cloned());
        fallback
    });
    let mut dict = Dict::new();
    for (key, value) in arguments {
        dict.insert(Value::Str(key), value);
    }
    let var_keyword = signature
        .0
        .iter()
        .find(|p| p.kind == ParamKind::VarKeyword)
        .map(|p| Value::Str(p.name.clone()));
    if let Some(name) = &var_keyword
        && let Some(entry) = dict.get_mut(name)
    {
        // `dict(arguments[var_keyword])`: in the fallback the entry is whatever the call
        // passed under that name.
        *entry = Value::Dict(dict_of(entry)?);
    }
    for param in ignore_params {
        dict.remove(&Value::Str(param.clone()));
        if let Some(name) = &var_keyword
            && let Some(Value::Dict(inner)) = dict.get_mut(name)
        {
            inner.remove(&Value::Str(param.clone()));
        }
    }
    Ok(dict)
}

/// The items of `iter(value)`, `None` for a value that is not iterable.
///
/// # Errors
///
/// `Unported` for an enum member or an object of another crate, whose iteration depends
/// on its class.
fn iterate(value: &Value) -> PyResult<Option<Vec<Value>>> {
    Ok(Some(match value {
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            items.clone()
        }
        Value::Str(text) => text.chars().map(|c| Value::Str(c.to_string())).collect(),
        Value::Bytes(data) => data.iter().map(|b| Value::from(i64::from(*b))).collect(),
        Value::Dict(dict) => dict.iter().map(|(key, _)| key.clone()).collect(),
        // `BaseModel.__iter__`: the fields, then the extra, as `(name, value)` pairs.
        Value::Model(model) => model
            .dict
            .iter()
            .filter(|(name, _)| !name.starts_with('_'))
            .chain(model.extra.iter().flatten())
            .map(|(name, value)| Value::Tuple(vec![Value::Str(name.clone()), value.clone()]))
            .collect(),
        Value::Enum(_) | Value::Ext(_) => {
            return Err(PyError::unported(format!(
                "dict() of a '{}' is not ported",
                value.type_name()
            )));
        }
        Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Exception(_) => {
            return Ok(None);
        }
    }))
}

/// `dict(value)` (`dict_merge` of a dict, `PyDict_MergeFromSeq2` of an iterable of pairs).
///
/// # Errors
///
/// `TypeError: 'int' object is not iterable`, `TypeError: cannot convert dictionary
/// update sequence element #0 to a sequence`, `ValueError: dictionary update sequence
/// element #0 has length 1; 2 is required`, `TypeError: unhashable type: 'list'`.
fn dict_of(value: &Value) -> PyResult<Dict> {
    if let Value::Dict(dict) = value {
        return Ok(dict.clone());
    }
    let items = iterate(value)?.ok_or_else(|| {
        PyError::type_error(format!("'{}' object is not iterable", value.type_name()))
    })?;
    let mut dict = Dict::new();
    for (i, item) in items.iter().enumerate() {
        let pair = iterate(item)?.ok_or_else(|| {
            PyError::type_error(format!(
                "cannot convert dictionary update sequence element #{i} to a sequence"
            ))
        })?;
        let [key, value] = <[Value; 2]>::try_from(pair).map_err(|pair| {
            PyError::value(format!(
                "dictionary update sequence element #{i} has length {}; 2 is required",
                pair.len()
            ))
        })?;
        if let Some(type_name) = crate::cachebox::unhashable_type(&key) {
            return Err(PyError::type_error(format!(
                "unhashable type: '{type_name}'"
            )));
        }
        dict.insert(key, value);
    }
    Ok(dict)
}

// ------------------------------------------------------------------------------ the wrapper

/// `key_context`: called with the arguments of each call, returns the `repr()` of its
/// result.
pub type KeyContextFn = Arc<dyn Fn(&[Value], &[(String, Value)]) -> PyResult<String> + Send + Sync>;

/// The decorated function as `cache_in_file` sees it.
#[derive(Debug, Clone)]
pub struct Function {
    /// `__name__` (in the log).
    pub name: String,
    /// `__qualname__` (in the log of `key_context_hold`).
    pub qualname: String,
    /// `inspect.signature(func)`.
    pub signature: Signature,
    /// `_get_func_code_hash(func)`: [`crate::digest::func_code_hash`] of a Python
    /// function, any text that changes with the behaviour for a Rust one.
    pub code_hash: String,
}

/// The arguments of `cache_in_file(...)`.
#[derive(Clone)]
pub struct Options {
    /// `ignore_params`.
    pub ignore_params: Vec<String>,
    /// `force_update` (`None` is `False`).
    pub force_update: bool,
    /// `until_date`, `until_datetime`, `with_ttl` (`None` each).
    pub validity: Validity,
    /// `mode` (`"wb+"`): with a `b`, results are pickled.
    pub mode: String,
    /// `delete` (`False`).
    pub delete: bool,
    /// `suffix` (`None`).
    pub suffix: Option<String>,
    /// `key_context` (`None`).
    pub key_context: Option<KeyContextFn>,
    /// `key_context_hold` (`None`).
    pub key_context_hold: Input,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ignore_params: Vec::new(),
            force_update: false,
            validity: Validity::default(),
            mode: "wb+".to_owned(),
            delete: false,
            suffix: None,
            key_context: None,
            key_context_hold: Input::None,
        }
    }
}

/// The control parameters of a call (popped from its keyword arguments in Python):
/// `Some` for a parameter the call gives, also as `None` (`Some(Input::None)`).
#[derive(Debug, Clone, Default)]
pub struct Control {
    /// `force_update=` (its truth).
    pub force_update: Option<bool>,
    /// `until_datetime=`.
    pub until_datetime: Option<Input>,
    /// `with_ttl=`.
    pub with_ttl: Option<Input>,
    /// `until_date=`.
    pub until_date: Option<Input>,
}

/// A function decorated with `cache_in_file`.
pub struct CacheInFile {
    func: Function,
    options: Options,
    hold: Option<Duration>,
}

fn states(registry: &Registry) -> Arc<KeyContextStates> {
    registry.class_vars::<KeyContextStates>()
}

impl CacheInFile {
    /// `cache_in_file(**options)(func)`.
    ///
    /// # Errors
    ///
    /// The errors of `to_duration(key_context_hold)`.
    pub fn new(func: Function, options: Options) -> PyResult<Self> {
        let hold = match &options.key_context_hold {
            Input::None => None,
            hold => Some(filestore::duration_of(hold)?),
        };
        Ok(Self {
            func,
            options,
            hold,
        })
    }

    /// `held_context`: the context hash to try for this call.
    fn held_context(
        &self,
        registry: &Registry,
        base_key: &str,
        context_hash: &str,
        force: bool,
    ) -> PyResult<String> {
        let states = states(registry);
        let mut states = states.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((active, switched_at, held)) = states.get(base_key).cloned() else {
            if states.len() >= KEY_CONTEXT_STATES_MAX {
                states.clear();
            }
            states.insert(base_key.to_owned(), (context_hash.to_owned(), None, None));
            return Ok(context_hash.to_owned());
        };
        if context_hash == active {
            if held.is_some() {
                states.insert(base_key.to_owned(), (active.clone(), switched_at, None));
            }
            return Ok(active);
        }
        if !force
            && let (Some(hold), Some(switched_at)) = (&self.hold, &switched_at)
            && filestore::now()?
                .py_cmp(&switched_at.plus_duration(hold)?)?
                .is_lt()
        {
            return Ok(active);
        }
        states.insert(
            base_key.to_owned(),
            (context_hash.to_owned(), Some(filestore::now()?), None),
        );
        Ok(context_hash.to_owned())
    }

    /// `switch_context`: use `context_hash` from now on.
    fn switch_context(registry: &Registry, base_key: &str, context_hash: &str) -> PyResult<()> {
        let states = states(registry);
        let mut states = states.0.lock().unwrap_or_else(PoisonError::into_inner);
        // `_hold_now()` under `_key_context_lock`: a thread that waited for the lock
        // starts its hold when it gets it.
        let now = filestore::now()?;
        states.insert(
            base_key.to_owned(),
            (context_hash.to_owned(), Some(now), None),
        );
        Ok(())
    }

    /// `report_held`: logs once per change that a changed context waits for its hold.
    fn report_held(&self, registry: &Registry, base_key: &str, context_hash: &str) -> PyResult<()> {
        let until = {
            let states = states(registry);
            let mut states = states.0.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((active, Some(switched_at), held)) = states.get(base_key).cloned() else {
                return Ok(());
            };
            if held.as_deref() == Some(context_hash) {
                return Ok(());
            }
            states.insert(
                base_key.to_owned(),
                (
                    active,
                    Some(switched_at.clone()),
                    Some(context_hash.to_owned()),
                ),
            );
            let hold = self
                .hold
                .as_ref()
                .ok_or_else(|| PyError::type_error("unsupported operand type(s) for +"))?;
            switched_at.plus_duration(hold)?
        };
        let text = filestore::datetime_text(&until, &Input::Bool(true))?;
        registry.log(
            Level::Info,
            format!(
                "{}: changed settings apply from {text} on; the cached result of the previous \
                 settings is used until then.",
                self.func.qualname
            ),
        );
        Ok(())
    }

    fn filter(expiry: &Validity) -> Filter {
        Filter {
            until_date: expiry.until_date.clone(),
            until_datetime: expiry.until_datetime.clone(),
            ttl_duration: expiry.with_ttl.clone(),
            ..Filter::default()
        }
    }

    fn binary(&self) -> bool {
        self.options.mode.contains('b')
    }

    /// The cached value of the file: `pickle.load(file)` or `file.read()`.
    fn read_cached(&self, file: &crate::pyfile::PyFile) -> PyResult<Value> {
        file.seek(0)?;
        match file.read()? {
            Data::Bytes(bytes) if self.binary() => pickle::loads(&bytes),
            Data::Text(text) if !self.binary() => Ok(Value::Str(text)),
            Data::Bytes(bytes) => Ok(Value::Bytes(bytes)),
            Data::Text(_) => Err(PyError::unported(
                "pickle.load of a text file is not ported",
            )),
        }
    }

    /// `pickle.dump(result, file)` or `file.write(result)`.
    fn write_result(&self, file: &crate::pyfile::PyFile, result: &Value) -> PyResult<()> {
        file.truncate(Some(0))?;
        if self.binary() {
            let data = pickle::dumps(result)?;
            file.write(&Data::Bytes(data))?;
        } else {
            match result {
                Value::Str(text) => {
                    file.write(&Data::Text(text.clone()))?;
                }
                other => {
                    return Err(PyError::type_error(format!(
                        "write() argument must be str, not {}",
                        other.type_name()
                    )));
                }
            }
        }
        Ok(())
    }

    /// The wrapper: the cached result of the call, or the result of `body`, cached.
    ///
    /// # Errors
    ///
    /// The errors of the key context, of the store and of `body` (a call that raises
    /// leaves no cache file). Errors of reading or writing the cache file are logged.
    pub fn call(
        &self,
        registry: &Registry,
        args: &[Value],
        kwargs: &[(String, Value)],
        control: &Control,
        body: impl FnOnce(&[Value], &[(String, Value)]) -> PyResult<Value>,
    ) -> PyResult<Value> {
        let mut force = control.force_update.unwrap_or(self.options.force_update);
        let expiry = if let Some(until_datetime) = &control.until_datetime {
            Validity {
                until_datetime: until_datetime.clone(),
                ..Validity::default()
            }
        } else if let Some(with_ttl) = &control.with_ttl {
            Validity {
                with_ttl: with_ttl.clone(),
                ..Validity::default()
            }
        } else if let Some(until_date) = &control.until_date {
            Validity {
                until_date: until_date.clone(),
                ..Validity::default()
            }
        } else {
            self.options.validity.clone()
        };
        let arguments = cache_key_arguments(
            &self.func.signature,
            args,
            kwargs,
            &self.options.ignore_params,
        )?;
        let base_key = Value::Dict(arguments)
            .try_repr()
            .map_err(|e| PyError::from(&e))?
            + &self.func.code_hash;
        let mut key = base_key.clone();
        let mut context_hash = String::new();
        let mut use_hash = String::new();
        if let Some(key_context) = &self.options.key_context {
            let context = key_context(args, kwargs)?;
            context_hash = sha256_hex(context.as_bytes());
            use_hash = context_hash.clone();
            if self.hold.is_some() {
                use_hash = self.held_context(registry, &base_key, &context_hash, force)?;
            }
            key = format!("{base_key}{use_hash}");
        }
        // `CacheFileStore()` at each use, as the reference: a body, a key context or another
        // thread may reset the singleton in between.
        let filter = Self::filter(&expiry);
        let mut cache_file = CacheFileStore::new(registry)?.get(registry, &key, &filter)?;
        if use_hash != context_hash {
            if cache_file.is_none() {
                Self::switch_context(registry, &base_key, &context_hash)?;
                key = format!("{base_key}{context_hash}");
                cache_file = CacheFileStore::new(registry)?.get(registry, &key, &filter)?;
            } else {
                self.report_held(registry, &base_key, &context_hash)?;
            }
        }
        let mut result = Value::None;
        if !force && let Some(file) = &cache_file {
            registry.log(
                Level::Debug,
                format!("Used cache file for function: {}", self.func.name),
            );
            match self.read_cached(file) {
                Ok(value) => result = value,
                Err(error) => {
                    registry.log(Level::Info, format!("Read failed: {}", error.message));
                    force = true;
                    if use_hash != context_hash {
                        Self::switch_context(registry, &base_key, &context_hash)?;
                        key = format!("{base_key}{context_hash}");
                    }
                }
            }
        }
        if force || cache_file.is_none() {
            result = body(args, kwargs)?;
            registry.log(
                Level::Debug,
                format!("Created cache file for function: {}", self.func.name),
            );
            let file = CacheFileStore::new(registry)?.create(
                registry,
                &key,
                &CreateOptions {
                    validity: expiry,
                    mode: self.options.mode.clone(),
                    delete: self.options.delete,
                    suffix: self.options.suffix.clone(),
                },
            )?;
            if let Err(error) = self.write_result(&file, &result) {
                registry.log(Level::Info, format!("Write failed: {}", error.message));
                CacheFileStore::new(registry)?.delete(
                    registry,
                    &key,
                    &Input::None,
                    &Input::None,
                    &Input::None,
                )?;
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eos_time::context::{Clock, Context, Environ, now_us, with_context};
    use eos_time::tzdb::TzSource;

    /// `cache.py:1122–1125`: `switch_context` reads `_hold_now()` under
    /// `_key_context_lock`. While another thread holds the lock and reads the clock
    /// (one second a read), a waiting switch is dated after the last of those reads.
    ///
    /// A switch that read the clock before it waited would be dated among those reads
    /// whenever its thread runs before they end, which the many reads make all but
    /// certain; the order of the port passes every time.
    #[test]
    fn a_switch_is_dated_when_it_gets_the_lock() {
        const START: i64 = 1_718_452_800;
        let registry = Arc::new(Registry::new());
        let base = Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Advancing {
                start: START * 1_000_000,
                step: 1_000_000,
            },
        );
        let shared = states(&registry);
        let held = shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (started, start) = std::sync::mpsc::channel();
        let (worker, clock) = (registry.clone(), base.clone());
        let switcher = std::thread::spawn(move || {
            with_context(clock, || {
                let _ = started.send(());
                CacheInFile::switch_context(&worker, "base", "new")
            })
        });
        start.recv().expect("switcher started");
        with_context(base.clone(), || {
            for _ in 0..200_000 {
                now_us();
            }
        });
        let reads = base.clock_reads();
        drop(held);
        switcher.join().expect("switcher").expect("switch");
        let state = shared
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get("base")
            .cloned()
            .expect("state");
        let switched_at =
            with_context(base, || state.1.expect("dated").int_timestamp()).expect("timestamp");
        assert!(
            switched_at >= START + reads - 1,
            "dated at read {} of {reads}",
            switched_at - START
        );
    }
}
