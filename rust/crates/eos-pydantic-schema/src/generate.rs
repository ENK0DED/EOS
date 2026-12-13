//! `GenerateJsonSchema` of pydantic 2.14.4 (`pydantic/json_schema.py`).

use std::collections::HashMap;

use eos_pydantic::schema::Extra;
use eos_pydantic::value::{CompareOp, PyErrorValue, Value, try_py_compare};

use crate::core::{
    ComputedNode, FieldNode, JsFunction, Kind, Lengths, Metadata, Node, NumberBounds, Ser,
    WhenUsed, extra_object, schema_alias_name,
};
use crate::encode::{encode_default, to_jsonable};
use crate::error::SchemaError;
use crate::json::{Json, Object, deduplicate, py_eq};
use crate::pystr::{cleandoc, core_ref_names, normalize_name, title_from_name};

/// The mode of a JSON Schema: of the data a model validates, or of the data it dumps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// `'validation'`.
    Validation,
    /// `'serialization'`.
    Serialization,
}

impl Mode {
    /// `_MODE_TITLE_MAPPING`.
    fn title(self) -> &'static str {
        match self {
            Self::Validation => "Input",
            Self::Serialization => "Output",
        }
    }
}

/// Which `GenerateJsonSchema` runs: pydantic's, or FastAPI's subclass with its own schema
/// of `bytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavor {
    Pydantic,
    FastApi,
}

/// A part of a core schema the generator handles: a schema or a field.
#[derive(Clone, Copy)]
enum Item<'a> {
    Schema(&'a Node),
    Field(&'a FieldNode),
    Computed(&'a ComputedNode),
}

impl<'a> Item<'a> {
    fn metadata(self) -> &'a Metadata {
        match self {
            Self::Schema(node) => &node.metadata,
            Self::Field(field) => &field.metadata,
            Self::Computed(field) => &field.metadata,
        }
    }
}

fn ref_object(json_ref: &str) -> Object {
    Object::of([("$ref", Json::str(json_ref))])
}

/// `KeyError(key)`: its text is the `repr` of the key.
fn key_error(key: &str) -> SchemaError {
    SchemaError::Declaration("KeyError", Value::Str(key.to_owned()).repr())
}

fn value_error(message: &str) -> SchemaError {
    SchemaError::Declaration("ValueError", message.to_owned())
}

/// A replacement field of a format string, as `parse_field` splits it.
struct ReplacementField {
    /// The field name: the key or index, then `.attribute` and `[index]` parts.
    name: String,
    /// Whether a `!conversion` or a `:format_spec` follows the name (an empty spec too).
    converted: bool,
}

/// `ref_template.format(model=defs_ref)`, with the errors of `str.format` as
/// `MarkupIterator_next` and `parse_field` of CPython's `Objects/stringlib/unicode_format.h`
/// raise them, field by field from the left.
///
/// The port writes literal text, the escaped braces `{{` and `}}`, and a plain `{model}`
/// field. A field on another key raises the `KeyError` of the key, a positional field the
/// `IndexError` of its index (there are no positional arguments). `{model}` with a
/// conversion, a format spec, an attribute or an index (`{model!s}`, `{model:>6}`,
/// `{model[0]}`), which Python formats, is [`SchemaError::Unsupported`], as is a field name
/// of decimal digits that are not ASCII.
fn format_template(template: &str, model: &str) -> Result<String, SchemaError> {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while let Some(&c) = chars.get(index) {
        index += 1;
        if c != '{' && c != '}' {
            out.push(c);
            continue;
        }
        let next = chars.get(index).copied();
        if next == Some(c) {
            out.push(c);
            index += 1;
        } else if c == '}' {
            return Err(value_error("Single '}' encountered in format string"));
        } else if next.is_none() {
            return Err(value_error("Single '{' encountered in format string"));
        } else {
            let field = parse_field(&chars, &mut index)?;
            out.push_str(&replacement(template, &field, model)?);
        }
    }
    Ok(out)
}

/// `parse_field`: reads a replacement field from after its `{` to after its `}`.
fn parse_field(chars: &[char], index: &mut usize) -> Result<ReplacementField, SchemaError> {
    let start = *index;
    let mut last = None;
    while let Some(&c) = chars.get(*index) {
        *index += 1;
        last = Some(c);
        match c {
            '{' => return Err(value_error("unexpected '{' in field name")),
            '[' => {
                while chars.get(*index).is_some_and(|&c| c != ']') {
                    *index += 1;
                }
            }
            '}' | ':' | '!' => break,
            _ => {}
        }
    }
    let name: String = chars[start..index.saturating_sub(1).max(start)]
        .iter()
        .collect();
    match last {
        Some('}') => Ok(ReplacementField {
            name,
            converted: false,
        }),
        Some(c @ ('!' | ':')) => {
            if c == '!' {
                if *index >= chars.len() {
                    return Err(value_error(
                        "end of string while looking for conversion specifier",
                    ));
                }
                *index += 1;
                if let Some(&after) = chars.get(*index) {
                    *index += 1;
                    if after == '}' {
                        return Ok(ReplacementField {
                            name,
                            converted: true,
                        });
                    }
                    if after != ':' {
                        return Err(value_error("expected ':' after conversion specifier"));
                    }
                }
            }
            let mut depth = 1;
            while let Some(&c) = chars.get(*index) {
                *index += 1;
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(ReplacementField {
                                name,
                                converted: true,
                            });
                        }
                    }
                    _ => {}
                }
            }
            Err(value_error("unmatched '{' in format spec"))
        }
        _ => Err(value_error("expected '}' before end of string")),
    }
}

/// The text of a replacement field with the only keyword argument `model`
/// (`get_field_object` and `field_name_split`): the part of the name before the first `.`
/// or `[` is looked up first, so a field on another key raises its `KeyError` whatever
/// follows.
fn replacement(
    template: &str,
    field: &ReplacementField,
    model: &str,
) -> Result<String, SchemaError> {
    let first = field.name.split(['.', '[']).next().unwrap_or_default();
    let positional = |position: &str| {
        SchemaError::Declaration(
            "IndexError",
            format!("Replacement index {position} out of range for positional args tuple"),
        )
    };
    if first.is_empty() {
        return Err(positional("0"));
    }
    // `get_integer` reads the digits from the left and raises `ValueError` as soon as the
    // number would exceed `PY_SSIZE_T_MAX`, also where a character that is not a digit
    // follows; at that character the name is a keyword.
    let mut position: i64 = 0;
    let mut is_index = true;
    for c in first.chars() {
        if let Some(digit) = c.to_digit(10) {
            let digit = i64::from(digit);
            if position > (i64::MAX - digit) / 10 {
                return Err(value_error("Too many decimal digits in format string"));
            }
            position = position * 10 + digit;
        } else if c.is_numeric() {
            return Err(SchemaError::Unsupported(format!(
                "the ref template {template:?}: a field name with a digit that is not ASCII"
            )));
        } else {
            is_index = false;
            break;
        }
    }
    if is_index {
        return Err(positional(&position.to_string()));
    }
    if first != "model" {
        return Err(key_error(first));
    }
    if field.converted || field.name != "model" {
        return Err(SchemaError::Unsupported(format!(
            "the ref template {template:?}: only a plain {{model}} field is ported"
        )));
    }
    Ok(model.to_owned())
}

/// `_is_nullable_schema`.
fn is_nullable(node: &Node) -> bool {
    match &node.kind {
        Kind::Default { schema, .. } => is_nullable(schema),
        Kind::Chain(steps) => steps.last().is_some_and(is_nullable),
        Kind::LaxOrStrict {
            lax,
            strict_schema,
            strict,
        } => is_nullable(if *strict { strict_schema } else { lax }),
        Kind::JsonOrPython { json, .. } => is_nullable(json),
        Kind::Nullable(_) => true,
        _ => node.function_inner().is_some_and(is_nullable),
    }
}

/// `_get_ser_schema_for_default_value`: a plain serializer without `info` on the schema or
/// below its validator functions.
fn ser_for_default(node: &Node) -> Option<&Ser> {
    if let Some(ser) = node.serialization.as_deref()
        && matches!(
            ser,
            Ser::FunctionPlain {
                info_arg: false,
                ..
            }
        )
    {
        return Some(ser);
    }
    node.function_inner().and_then(ser_for_default)
}

/// The type of a JSON value as `type(e)` of Python names it, for `literal_schema` and
/// `enum_schema`.
fn py_type(value: &Json) -> &'static str {
    match value {
        Json::Null => "NoneType",
        Json::Bool(_) => "bool",
        Json::Int(_) => "int",
        Json::Float(_) => "float",
        Json::Str(_) => "str",
        Json::Array(_) => "list",
        Json::Object(_) => "dict",
    }
}

fn all_of_type(values: &[Json], name: &str) -> bool {
    !values.is_empty() && values.iter().all(|v| py_type(v) == name)
}

/// `enum_schema` of the generator without its `type`: the title, the description (not
/// the default docstring `An enumeration.`) and the values.
fn enum_json(name: &str, doc: Option<&str>, expected: Vec<Json>) -> Object {
    let mut json = Object::of([("title", Json::str(name))]);
    if let Some(doc) = doc.filter(|d| !d.is_empty()) {
        let description = cleandoc(doc);
        if description != "An enumeration." {
            json.insert("description", Json::Str(description));
        }
    }
    json.insert("enum", Json::Array(expected));
    json
}

/// The definitions of a generator: `DefsRef` to the JSON Schema, in insertion order.
#[derive(Clone, Default)]
struct Definitions(Vec<(String, Object)>);

impl Definitions {
    fn get(&self, key: &str) -> Option<&Object> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Object> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn contains(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }

    fn insert(&mut self, key: String, value: Object) {
        match self.get_mut(&key) {
            Some(slot) => *slot = value,
            None => self.0.push((key, value)),
        }
    }

    fn to_object(&self) -> Object {
        Object::of(
            self.0
                .iter()
                .map(|(k, v)| (k.clone(), Json::Object(v.clone()))),
        )
    }
}

/// The renaming of the definitions to their shortest unambiguous names
/// (`_DefinitionsRemapping`).
struct Remapping {
    defs: HashMap<String, String>,
    json: HashMap<String, String>,
}

impl Remapping {
    fn defs_ref<'a>(&'a self, key: &'a str) -> &'a str {
        self.defs.get(key).map_or(key, String::as_str)
    }

    /// `remap_json_schema`: every string that is a JSON ref, every `$ref` and the keys of
    /// `$defs`, changed in place.
    fn remap(&self, value: &mut Json) -> Result<(), SchemaError> {
        match value {
            Json::Str(text) => {
                if let Some(new) = self.json.get(text.as_str()) {
                    *text = new.clone();
                }
            }
            Json::Array(items) => {
                for item in items {
                    self.remap(item)?;
                }
            }
            Json::Object(object) => self.remap_object(object)?,
            _ => {}
        }
        Ok(())
    }

    fn remap_object(&self, object: &mut Object) -> Result<(), SchemaError> {
        for (key, value) in object.iter_mut() {
            if key == "$defs" {
                let Json::Object(defs) = value else {
                    return Err(SchemaError::Declaration(
                        "AttributeError",
                        format!("'{}' object has no attribute 'items'", value.type_name()),
                    ));
                };
                let mut remapped = Object::new();
                for (name, mut definition) in std::mem::take(defs).into_entries() {
                    self.remap(&mut definition)?;
                    remapped.insert(self.defs_ref(&name).to_owned(), definition);
                }
                *defs = remapped;
            } else {
                self.remap(value)?;
            }
        }
        Ok(())
    }
}

/// `GenerateJsonSchema`.
pub(crate) struct Generator {
    by_alias_arg: Option<bool>,
    by_alias: bool,
    /// `validate_by_alias` of the config of each model being generated, innermost last
    /// (`_config_wrapper_stack`).
    validate_by_alias: Vec<bool>,
    ref_template: String,
    flavor: Flavor,
    mode: Mode,
    core_to_json_refs: HashMap<(String, Mode), String>,
    core_to_defs_refs: HashMap<(String, Mode), String>,
    json_to_defs_refs: HashMap<String, String>,
    definitions: Definitions,
    prioritized: Vec<(String, Vec<String>)>,
    collision_counter: HashMap<String, usize>,
    collision_index: HashMap<String, usize>,
    invalid: Vec<(String, SchemaError)>,
    warnings: Vec<String>,
}

impl Generator {
    pub(crate) fn new(by_alias: Option<bool>, ref_template: &str, flavor: Flavor) -> Self {
        Self {
            by_alias_arg: by_alias,
            by_alias: by_alias != Some(false),
            validate_by_alias: Vec::new(),
            ref_template: ref_template.to_owned(),
            flavor,
            mode: Mode::Validation,
            core_to_json_refs: HashMap::new(),
            core_to_defs_refs: HashMap::new(),
            json_to_defs_refs: HashMap::new(),
            definitions: Definitions::default(),
            prioritized: Vec::new(),
            collision_counter: HashMap::new(),
            collision_index: HashMap::new(),
            invalid: Vec::new(),
            warnings: Vec::new(),
        }
    }

    /// The warnings the generation emitted (`"{detail} [{kind}]"`).
    pub(crate) fn into_warnings(self) -> Vec<String> {
        self.warnings
    }

    /// `generate(schema, mode)`.
    pub(crate) fn generate(&mut self, schema: &Node, mode: Mode) -> Result<Object, SchemaError> {
        self.mode = mode;
        let mut json = self.generate_inner(Item::Schema(schema))?;
        let counts = self.json_ref_counts(&json)?;
        if let Some(value) = json
            .get("$ref")
            .filter(|value| **value != Json::Null)
            .cloned()
        {
            let (json_ref, referenced) = self.definition_of(&value)?;
            let referenced = referenced.cloned();
            if counts.get(json_ref) == Some(&1)
                && let Some(referenced) = referenced
                && json.len() == 1
            {
                json = referenced;
            }
        }
        self.garbage_collect(&json)?;
        let remapping = self.definitions_remapping()?;
        if !self.definitions.0.is_empty() {
            json.insert("$defs", Json::Object(self.definitions.to_object()));
        }
        remapping.remap_object(&mut json)?;
        Ok(sort(&json, None))
    }

    /// `generate_definitions(inputs)`: the schema of each input, and the sorted
    /// definitions.
    pub(crate) fn generate_definitions(
        &mut self,
        inputs: &[(Mode, &Node)],
    ) -> Result<(Vec<Object>, Object), SchemaError> {
        for (mode, schema) in inputs {
            self.mode = *mode;
            self.generate_inner(Item::Schema(schema))?;
        }
        let remapping = self.definitions_remapping()?;
        let mut schemas = Vec::new();
        for (mode, schema) in inputs {
            self.mode = *mode;
            let mut json = self.generate_inner(Item::Schema(schema))?;
            remapping.remap_object(&mut json)?;
            schemas.push(json);
        }
        let mut wrapper = Object::of([("$defs", Json::Object(self.definitions.to_object()))]);
        remapping.remap_object(&mut wrapper)?;
        let definitions = match wrapper.remove("$defs") {
            Some(Json::Object(defs)) => defs,
            _ => Object::new(),
        };
        Ok((schemas, sort(&definitions, None)))
    }

    fn emit_warning(&mut self, kind: &str, detail: &str) {
        // `ignored_warning_kinds = {'skipped-choice'}`.
        if kind != "skipped-choice" {
            self.warnings.push(format!("{detail} [{kind}]"));
        }
    }

    fn generate_inner(&mut self, item: Item<'_>) -> Result<Object, SchemaError> {
        if let Item::Schema(node) = item
            && let Some(reference) = &node.reference
        {
            let key = (reference.clone(), self.mode);
            if let Some(defs_ref) = self.core_to_defs_refs.get(&key)
                && self.definitions.contains(defs_ref)
            {
                return Ok(ref_object(&self.core_to_json_refs[&key]));
            }
        }
        let metadata = item.metadata();
        let without_members = metadata.js_functions.iter().find_map(|f| match f {
            JsFunction::EnumWithoutMembers { name, doc } => Some((name, doc)),
            JsFunction::AddKeys(_) | JsFunction::Replace { .. } => None,
        });
        // `get_json_schema_no_cases` calls the handler (with the updates and the extra of
        // the metadata below) with an enum schema of its own, not with the is-instance
        // schema; then `js_function` writes the enum's title and description over them.
        // A `__get_pydantic_json_schema__` that states the schema of the mode does not call
        // the handler it wraps, so neither the schema of the core schema nor the updates and
        // the extra of the metadata (inner handlers of the chain) are generated.
        let replaced = metadata.js_functions.iter().any(|f| match f {
            JsFunction::Replace {
                validation,
                serialization,
            } => match self.mode {
                Mode::Validation => validation.is_some(),
                Mode::Serialization => serialization.is_some(),
            },
            JsFunction::AddKeys(_) | JsFunction::EnumWithoutMembers { .. } => false,
        });
        let mut json = match without_members {
            _ if replaced => Object::new(),
            Some((name, doc)) => enum_json(name, doc.as_deref(), Vec::new()),
            None => self.handler(item)?,
        };
        if !replaced
            && let Some(updates) = &metadata.js_updates
            && !updates.is_empty()
        {
            json.update(updates);
        }
        if !replaced
            && let Some(extra) = &metadata.js_extra
            && !extra.is_empty()
        {
            json.update(&extra_object(&Value::Dict(extra.clone()))?);
        }
        for function in &metadata.js_functions {
            json = self.js_function(function, item, json)?;
        }
        if let Item::Schema(node) = item {
            if matches!(node.kind, Kind::Model { .. }) {
                json = self.model_js_function(node, json)?;
            }
            json = self.populate_defs(node, json)?;
        }
        Ok(json)
    }

    /// The function `BaseModel.__get_pydantic_json_schema__` that pydantic adds to the
    /// schema of every model, around the handler (`new_handler_func`): it returns the
    /// schema it gets, then `populate_defs` and the handler's `resolve_ref_schema`. That
    /// fails where the schema of the model is a reference to the model itself (a root
    /// model whose serializer returns the model): the definition is not stored yet.
    fn model_js_function(&mut self, node: &Node, json: Object) -> Result<Object, SchemaError> {
        let json = self.populate_defs(node, json)?;
        let Some(value) = json.get("$ref") else {
            return Ok(json);
        };
        let (reference, found) = self.definition_of(value)?;
        match found {
            Some(found) => Ok(found.clone()),
            None => Err(SchemaError::Declaration(
                "LookupError",
                format!(
                    "Could not find a ref for {reference}. Maybe you tried to call \
                     resolve_ref_schema from within a recursive model?"
                ),
            )),
        }
    }

    /// One function of `pydantic_js_functions` around the handler (`new_handler_func`).
    fn js_function(
        &mut self,
        function: &JsFunction,
        item: Item<'_>,
        inner: Object,
    ) -> Result<Object, SchemaError> {
        let mut json = inner;
        match function {
            JsFunction::AddKeys(keys) => json.update(keys),
            JsFunction::Replace {
                validation,
                serialization,
            } => {
                let stated = match self.mode {
                    Mode::Validation => validation,
                    Mode::Serialization => serialization,
                };
                if let Some(stated) = stated {
                    json = stated.clone();
                }
            }
            JsFunction::EnumWithoutMembers { name, doc } => {
                // `handler.resolve_ref_schema(json_schema).update(js_updates)`, returning
                // `json_schema`.
                let mut updates = enum_json(name, doc.as_deref(), Vec::new());
                updates.remove("enum");
                match self.handler_resolve_ref(&json)? {
                    Some(defs_ref) => {
                        if let Some(stored) = self.definitions.get_mut(&defs_ref) {
                            stored.update(&updates);
                        }
                    }
                    None => json.update(&updates),
                }
            }
        }
        if let Item::Schema(node) = item {
            json = self.populate_defs(node, json)?;
        }
        // `current_handler.resolve_ref_schema(json_schema)`.
        let defs_ref = self.handler_resolve_ref(&json)?;
        let mut original = defs_ref
            .as_ref()
            .and_then(|defs_ref| self.definitions.get(defs_ref))
            .cloned()
            .unwrap_or_else(|| json.clone());
        let had_ref = json.remove("$ref").is_some_and(|r| r.as_str() != Some(""));
        if had_ref && !json.is_empty() {
            original.update(&json);
            if let Some(defs_ref) = defs_ref
                && let Some(stored) = self.definitions.get_mut(&defs_ref)
            {
                stored.update(&json);
            }
        }
        Ok(original)
    }

    fn populate_defs(&mut self, node: &Node, json: Object) -> Result<Object, SchemaError> {
        let Some(reference) = &node.reference else {
            return Ok(json);
        };
        let (defs_ref, ref_json) = self.cache_defs_ref_schema(reference)?;
        let json_ref = ref_json.get("$ref").cloned();
        if json.get("$ref") != json_ref.as_ref() {
            self.definitions.insert(defs_ref.clone(), json);
            self.invalid.retain(|(k, _)| *k != defs_ref);
        }
        Ok(ref_json)
    }

    fn handler(&mut self, item: Item<'_>) -> Result<Object, SchemaError> {
        match item {
            Item::Field(field) => self.generate_inner(Item::Schema(&field.schema)),
            Item::Computed(field) => self.generate_inner(Item::Schema(&field.return_schema)),
            Item::Schema(node) => {
                if self.mode == Mode::Serialization
                    && let Some(ser) = node.serialization.as_deref()
                    && let Some(json) = self.ser_schema(ser)?
                {
                    if matches!(
                        ser.when_used(),
                        WhenUsed::UnlessNone | WhenUsed::JsonUnlessNone
                    ) && is_nullable(node)
                    {
                        let null = Object::of([("type", Json::str("null"))]);
                        return self.union_of(vec![null, json]);
                    }
                    return Ok(json);
                }
                self.schema_method(node)
            }
        }
    }

    fn ser_schema(&mut self, ser: &Ser) -> Result<Option<Object>, SchemaError> {
        match ser {
            Ser::FunctionPlain { return_schema, .. } | Ser::FunctionWrap { return_schema, .. } => {
                match return_schema {
                    Some(schema) => Ok(Some(self.generate_inner(Item::Schema(schema))?)),
                    None => Ok(None),
                }
            }
            Ser::ToString => Ok(Some(Object::of([("type", Json::str("string"))]))),
            Ser::Simple => Ok(None),
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one arm per core schema type, as pydantic's methods"
    )]
    fn schema_method(&mut self, node: &Node) -> Result<Object, SchemaError> {
        let string = |format: &str| {
            Object::of([("type", Json::str("string")), ("format", Json::str(format))])
        };
        Ok(match &node.kind {
            Kind::Any => Object::new(),
            Kind::None => Object::of([("type", Json::str("null"))]),
            Kind::Bool => Object::of([("type", Json::str("boolean"))]),
            Kind::Int(bounds) => number_schema("integer", bounds),
            Kind::Float(bounds) => number_schema("number", bounds),
            Kind::Str { lengths, pattern } => {
                let mut json = Object::of([("type", Json::str("string"))]);
                string_lengths(&mut json, *lengths);
                if let Some(pattern) = pattern {
                    json.insert("pattern", Json::str(pattern));
                }
                json
            }
            Kind::Bytes(lengths) => {
                let mut json = match self.flavor {
                    Flavor::Pydantic => string("binary"),
                    Flavor::FastApi => Object::of([
                        ("type", Json::str("string")),
                        ("contentMediaType", Json::str("application/octet-stream")),
                    ]),
                };
                string_lengths(&mut json, *lengths);
                json
            }
            Kind::Date => string("date"),
            Kind::Time => string("time"),
            Kind::Datetime => string("date-time"),
            Kind::Timedelta => string("duration"),
            Kind::Uuid => string("uuid"),
            Kind::Literal(values) => literal_schema(values)?,
            Kind::Enum { class, doc } => {
                let expected = class
                    .members
                    .iter()
                    .map(|(_, value)| to_jsonable(value, true))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut json = enum_json(&class.name, doc.as_deref(), expected.clone());
                if let Some(name) = [
                    ("str", "string"),
                    ("int", "integer"),
                    ("float", "number"),
                    ("bool", "boolean"),
                    ("list", "array"),
                ]
                .iter()
                .find(|(t, _)| all_of_type(&expected, t))
                .map(|(_, n)| *n)
                {
                    json.insert("type", Json::str(name));
                }
                json
            }
            Kind::Nullable(inner) => {
                let null = Object::of([("type", Json::str("null"))]);
                let inner = self.generate_inner(Item::Schema(inner))?;
                if py_eq(&Json::Object(inner.clone()), &Json::Object(null.clone())) {
                    null
                } else {
                    self.union_of(vec![inner, null])?
                }
            }
            Kind::Union(choices) => {
                let mut generated = Vec::new();
                for choice in choices {
                    match self.generate_inner(Item::Schema(choice)) {
                        Ok(json) => generated.push(json),
                        Err(SchemaError::InvalidForJsonSchema(message)) => {
                            self.emit_warning("skipped-choice", &message);
                        }
                        Err(other) => return Err(other),
                    }
                }
                if generated.len() == 1 {
                    generated.remove(0)
                } else {
                    self.union_of(generated)?
                }
            }
            Kind::TaggedUnion {
                discriminator,
                alias,
                choices,
            } => self.tagged_union(discriminator, alias.as_deref(), choices)?,
            Kind::List { items, lengths } => {
                let items = self.generate_inner(Item::Schema(items))?;
                let mut json =
                    Object::of([("type", Json::str("array")), ("items", Json::Object(items))]);
                array_lengths(&mut json, *lengths);
                json
            }
            Kind::Tuple {
                items,
                variadic,
                lengths,
            } => {
                let mut json = Object::of([("type", Json::str("array"))]);
                if let Some(index) = *variadic {
                    if index > 0 {
                        json.insert("minItems", Json::length(index));
                        let mut prefix = Vec::new();
                        for item in items.iter().take(index) {
                            prefix.push(Json::Object(self.generate_inner(Item::Schema(item))?));
                        }
                        json.insert("prefixItems", Json::Array(prefix));
                    }
                    if index + 1 == items.len() {
                        let item = self.generate_inner(Item::Schema(&items[index]))?;
                        json.insert("items", Json::Object(item));
                    } else {
                        json.insert("items", Json::Bool(true));
                    }
                } else {
                    let mut prefix = Vec::new();
                    for item in items {
                        prefix.push(Json::Object(self.generate_inner(Item::Schema(item))?));
                    }
                    let count = Json::length(prefix.len());
                    if !prefix.is_empty() {
                        json.insert("prefixItems", Json::Array(prefix));
                    }
                    json.insert("minItems", count.clone());
                    json.insert("maxItems", count);
                }
                array_lengths(&mut json, *lengths);
                json
            }
            Kind::Set { items, lengths, .. } => {
                let items = self.generate_inner(Item::Schema(items))?;
                let mut json = Object::of([
                    ("type", Json::str("array")),
                    ("uniqueItems", Json::Bool(true)),
                    ("items", Json::Object(items)),
                ]);
                array_lengths(&mut json, *lengths);
                json
            }
            Kind::Dict {
                keys,
                values,
                lengths,
            } => self.dict_schema(keys, values, *lengths)?,
            Kind::FunctionBefore { schema, input } | Kind::FunctionWrap { schema, input } => {
                match input {
                    Some(input) if self.mode == Mode::Validation => {
                        self.generate_inner(Item::Schema(input))?
                    }
                    _ => self.generate_inner(Item::Schema(schema))?,
                }
            }
            Kind::FunctionAfter(schema) => self.generate_inner(Item::Schema(schema))?,
            Kind::FunctionPlain { input, function } => match input {
                Some(input) if self.mode == Mode::Validation => {
                    self.generate_inner(Item::Schema(input))?
                }
                _ => {
                    let Some(function) = function else {
                        return Err(SchemaError::Unsupported(
                            "the error of a plain validator whose function the port does not have"
                                .to_owned(),
                        ));
                    };
                    return Err(SchemaError::InvalidForJsonSchema(format!(
                        "Cannot generate a JsonSchema for core_schema.PlainValidatorFunctionSchema ({function})"
                    )));
                }
            },
            Kind::Default { schema, default } => self.default_schema(schema, default.as_ref())?,
            Kind::Chain(steps) => {
                let step = match self.mode {
                    Mode::Validation => steps.first(),
                    Mode::Serialization => steps.last(),
                };
                match step {
                    Some(step) => self.generate_inner(Item::Schema(step))?,
                    None => {
                        return Err(SchemaError::Declaration(
                            "IndexError",
                            "list index out of range".to_owned(),
                        ));
                    }
                }
            }
            Kind::LaxOrStrict {
                lax,
                strict_schema,
                strict,
            } => self.generate_inner(Item::Schema(if *strict { strict_schema } else { lax }))?,
            Kind::JsonOrPython { json, .. } => self.generate_inner(Item::Schema(json))?,
            Kind::IsInstance(class) => {
                return Err(SchemaError::InvalidForJsonSchema(format!(
                    "Cannot generate a JsonSchema for core_schema.IsInstanceSchema ({class})"
                )));
            }
            Kind::ModelFields { fields, computed } => self.model_fields(fields, computed)?,
            Kind::Model { class, schema } => {
                self.validate_by_alias
                    .push(class.class.config.validate_by_alias.unwrap_or(true));
                let inner = self.generate_inner(Item::Schema(schema));
                self.validate_by_alias.pop();
                let mut json = inner?;
                if !json.contains("title") {
                    json.insert("title", Json::str(class.name()));
                }
                if let Some(doc) = class.doc().filter(|d| !d.is_empty()) {
                    json.set_default("description", Json::Str(cleandoc(doc)));
                }
                if !json.contains("additionalProperties") {
                    match class.class.config.extra {
                        Extra::Allow => json.insert("additionalProperties", Json::Bool(true)),
                        Extra::Forbid => json.insert("additionalProperties", Json::Bool(false)),
                        Extra::Ignore => {}
                    }
                }
                if class.class.root
                    && let Some(extra) = class
                        .class
                        .fields
                        .first()
                        .and_then(|root| root.field.json_schema_extra.as_ref())
                {
                    let extra = extra_object(extra)?;
                    if !extra.is_empty() {
                        json.update(&extra);
                    }
                }
                json
            }
            Kind::DefinitionRef(reference) => self.cache_defs_ref_schema(reference)?.1,
            Kind::Definitions {
                schema,
                definitions,
            } => {
                for definition in definitions {
                    match self.generate_inner(Item::Schema(definition)) {
                        Ok(_) => {}
                        Err(error @ SchemaError::InvalidForJsonSchema(_)) => {
                            let reference = definition.reference.clone().unwrap_or_default();
                            let defs_ref = self.defs_ref(&reference, self.mode);
                            self.invalid.retain(|(k, _)| *k != defs_ref);
                            self.invalid.push((defs_ref, error));
                        }
                        Err(other) => return Err(other),
                    }
                }
                self.generate_inner(Item::Schema(schema))?
            }
        })
    }

    fn tagged_union(
        &mut self,
        discriminator: &str,
        alias: Option<&str>,
        choices: &[(Value, Node)],
    ) -> Result<Object, SchemaError> {
        let mut generated = Object::new();
        for (tag, choice) in choices {
            let key = match tag {
                Value::Enum(member) => member.value().str(),
                Value::Bool(true) => "true".to_owned(),
                Value::Bool(false) => "false".to_owned(),
                Value::None => "null".to_owned(),
                other => other.str(),
            };
            match self.generate_inner(Item::Schema(choice)) {
                Ok(json) => generated.insert(key, Json::Object(json)),
                Err(SchemaError::InvalidForJsonSchema(message)) => {
                    self.emit_warning("skipped-choice", &message);
                }
                Err(other) => return Err(other),
            }
        }
        let one_of = deduplicate(generated.values().cloned().collect());
        let property = match alias {
            None => Some(discriminator.to_owned()),
            Some(alias) => self.extract_discriminator(&[discriminator, alias], &one_of)?,
        };
        let mut json = Object::of([("oneOf", Json::Array(one_of))]);
        let Some(property) = property else {
            return Ok(json);
        };
        let mapping = Object::of(generated.iter().map(|(key, value)| {
            let target = match value {
                Json::Object(object) => {
                    object.get("$ref").cloned().unwrap_or_else(|| value.clone())
                }
                other => other.clone(),
            };
            (key.clone(), target)
        }));
        json.insert(
            "discriminator",
            Json::Object(Object::of([
                ("propertyName", Json::Str(property)),
                ("mapping", Json::Object(mapping)),
            ])),
        );
        Ok(json)
    }

    /// `_extract_discriminator` of a discriminator `[[name], [alias]]`: the first of them
    /// that is a property of every choice, each choice resolved through its `$ref`s
    /// (`resolve_ref_schema`; a reference to a definition not generated yet emits the
    /// warning `skipped-discriminator` and counts as a choice without properties).
    fn extract_discriminator(
        &mut self,
        paths: &[&str],
        one_of: &[Json],
    ) -> Result<Option<String>, SchemaError> {
        for path in paths {
            let mut on_all = true;
            for choice in one_of {
                let mut resolved = match choice {
                    Json::Object(object) => Some(object),
                    _ => None,
                };
                while let Some(json_ref) = resolved.and_then(|object| object.get("$ref")) {
                    let (reference, found) = self.definition_of(json_ref)?;
                    if found.is_none() {
                        let detail = format!("Cannot update undefined schema for $ref={reference}");
                        resolved = None;
                        self.emit_warning("skipped-discriminator", &detail);
                        break;
                    }
                    resolved = found;
                }
                let has = resolved
                    .and_then(|object| object.get("properties"))
                    .is_some_and(|properties| match properties {
                        Json::Object(properties) => properties.contains(path),
                        _ => false,
                    });
                if !has {
                    on_all = false;
                    break;
                }
            }
            if on_all {
                return Ok(Some((*path).to_owned()));
            }
        }
        Ok(None)
    }

    fn dict_schema(
        &mut self,
        keys: &Node,
        values: &Node,
        lengths: Lengths,
    ) -> Result<Object, SchemaError> {
        let mut json = Object::of([("type", Json::str("object"))]);
        let mut keys_schema = self.generate_inner(Item::Schema(keys))?;
        let keys_pattern = if keys_schema.contains("$ref") {
            None
        } else {
            let pattern = keys_schema.remove("pattern");
            keys_schema.remove("title");
            pattern
        };
        let mut values_schema = self.generate_inner(Item::Schema(values))?;
        values_schema.remove("title");
        if !values_schema.is_empty() || keys_pattern.is_some() {
            match keys_pattern {
                None => json.insert("additionalProperties", Json::Object(values_schema)),
                Some(pattern) => {
                    let Some(pattern) = pattern.as_str() else {
                        return Err(SchemaError::Declaration(
                            "TypeError",
                            "unhashable pattern of a dict key".to_owned(),
                        ));
                    };
                    json.insert(
                        "patternProperties",
                        Json::Object(Object::of([(pattern, Json::Object(values_schema))])),
                    );
                }
            }
        } else {
            json.insert("additionalProperties", Json::Bool(true));
        }
        if (keys_schema.get("type") == Some(&Json::str("string")) && keys_schema.len() > 1)
            || keys_schema.contains("$ref")
        {
            keys_schema.remove("type");
            json.insert("propertyNames", Json::Object(keys_schema));
        }
        if let Some(min) = lengths.min_length {
            json.insert("minProperties", Json::length(min));
        }
        if let Some(max) = lengths.max_length {
            json.insert("maxProperties", Json::length(max));
        }
        Ok(json)
    }

    fn default_schema(
        &mut self,
        schema: &Node,
        default: Option<&Value>,
    ) -> Result<Object, SchemaError> {
        let mut json = self.generate_inner(Item::Schema(schema))?;
        let Some(default) = default else {
            return Ok(json);
        };
        let mut default = default.clone();
        if self.mode == Mode::Serialization
            && let Some(Ser::FunctionPlain {
                function,
                when_used,
                ..
            }) = ser_for_default(schema)
            && !(matches!(default, Value::None)
                && matches!(when_used, WhenUsed::UnlessNone | WhenUsed::JsonUnlessNone))
        {
            let Some(function) = function else {
                return Err(SchemaError::Unsupported(
                    "the plain serializer of a default that the port does not have".to_owned(),
                ));
            };
            match function(&default) {
                Ok(value) => default = value,
                Err(_) => {
                    let detail = format!(
                        "Unable to serialize value {} with the plain serializer; excluding default from JSON schema",
                        default.repr()
                    );
                    self.emit_warning("non-serializable-default", &detail);
                    return Ok(json);
                }
            }
        }
        if let Value::Set(items) | Value::FrozenSet(items) = &default
            && items.len() > 1
        {
            if items.iter().any(holds_nan) {
                return Err(SchemaError::Unsupported(
                    "a set default of more than one item with a NaN, which Python sorts by \
                     the order of the set"
                        .to_owned(),
                ));
            }
            if let Some(sorted) = py_sorted(items)? {
                default = Value::List(sorted);
            }
        }
        match encode_default(&default, self.by_alias) {
            Ok(encoded) => json.insert("default", encoded),
            Err(SchemaError::Serialization(_) | SchemaError::UnicodeDecode(_)) => {
                let detail = format!(
                    "Default value {} is not JSON serializable; excluding default from JSON schema",
                    default.str()
                );
                self.emit_warning("non-serializable-default", &detail);
            }
            Err(other) => return Err(other),
        }
        Ok(json)
    }

    fn model_fields(
        &mut self,
        fields: &[FieldNode],
        computed: &[ComputedNode],
    ) -> Result<Object, SchemaError> {
        let mut named: Vec<(String, bool, Item<'_>)> = Vec::new();
        for field in fields {
            if self.mode == Mode::Serialization && field.serialization_exclude {
                continue;
            }
            let required = !matches!(field.schema.kind, Kind::Default { .. });
            named.push((field.name.clone(), required, Item::Field(field)));
        }
        if self.mode == Mode::Serialization {
            for field in computed {
                named.push((field.name.clone(), true, Item::Computed(field)));
            }
        }
        let mut properties = Object::new();
        let mut required_fields: Vec<Json> = Vec::new();
        for (mut name, required, item) in named {
            if self.by_alias {
                name = self.alias_name(item, name);
            }
            let mut json = self.generate_inner(item)?;
            if !json.contains("title") && field_title_should_be_set(item) {
                json.insert("title", Json::Str(title_from_name(&name)?));
            }
            let json = self.handle_ref_overrides(json)?;
            properties.insert(name.clone(), Json::Object(json));
            if required {
                required_fields.push(Json::Str(name));
            }
        }
        let mut json = Object::of([
            ("type", Json::str("object")),
            ("properties", Json::Object(properties)),
        ]);
        if !required_fields.is_empty() {
            json.insert("required", Json::Array(required_fields));
        }
        Ok(json)
    }

    /// `_get_alias_name`.
    fn alias_name(&self, item: Item<'_>, name: String) -> String {
        match item {
            Item::Computed(field) => field.alias.clone().unwrap_or(name),
            Item::Field(field) => match self.mode {
                Mode::Validation => {
                    let config = self.validate_by_alias.last().copied().unwrap_or(true);
                    if self.by_alias_arg.unwrap_or(config) {
                        field
                            .validation_alias
                            .as_ref()
                            .and_then(schema_alias_name)
                            .map_or(name, str::to_owned)
                    } else {
                        name
                    }
                }
                Mode::Serialization => field.serialization_alias.clone().unwrap_or(name),
            },
            Item::Schema(_) => name,
        }
    }

    /// `handle_ref_overrides`: the keys beside a `$ref` that the definition already has
    /// with an equal value are dropped, once the definition exists.
    fn handle_ref_overrides(&self, mut json: Object) -> Result<Object, SchemaError> {
        let Some(json_ref) = json.get("$ref") else {
            return Ok(json);
        };
        let Some(referenced) = self.definition_of(json_ref)?.1 else {
            return Ok(json);
        };
        let redundant: Vec<String> = json
            .iter()
            .filter(|(key, value)| {
                *key != "$ref" && referenced.get(key).is_some_and(|other| py_eq(other, value))
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in redundant {
            json.remove(&key);
        }
        Ok(json)
    }

    fn union_of(&self, schemas: Vec<Object>) -> Result<Object, SchemaError> {
        let mut members: Vec<Json> = Vec::new();
        for schema in schemas {
            match schema.get("anyOf") {
                Some(Json::Array(items)) if schema.len() == 1 => {
                    members.extend(items.iter().cloned())
                }
                _ => members.push(Json::Object(schema)),
            }
        }
        let mut members = deduplicate(members);
        if members.len() == 1 {
            return match members.remove(0) {
                Json::Object(object) => Ok(object),
                _ => Err(SchemaError::Unsupported(
                    "an anyOf member that is not a dict".to_owned(),
                )),
            };
        }
        Ok(Object::of([("anyOf", Json::Array(members))]))
    }

    /// `get_schema_from_definitions(json_schema['$ref'])` with the value as the declaration
    /// left it: a value that is not text is a key of no definition, so the lookup raises the
    /// `TypeError` of an unhashable value or the `AttributeError` of `json_ref.startswith`.
    /// Returns the ref with its definition.
    fn definition_of<'v>(
        &self,
        value: &'v Json,
    ) -> Result<(&'v str, Option<&Object>), SchemaError> {
        match value {
            Json::Str(json_ref) => Ok((json_ref, self.schema_from_definitions(json_ref)?)),
            Json::Object(_) | Json::Array(_) => Err(SchemaError::Declaration(
                "TypeError",
                format!("unhashable type: '{}'", value.type_name()),
            )),
            other => Err(SchemaError::Declaration(
                "AttributeError",
                format!(
                    "'{}' object has no attribute 'startswith'",
                    other.type_name()
                ),
            )),
        }
    }

    fn schema_from_definitions(&self, json_ref: &str) -> Result<Option<&Object>, SchemaError> {
        match self.json_to_defs_refs.get(json_ref) {
            Some(defs_ref) => {
                if let Some((_, error)) = self.invalid.iter().find(|(k, _)| k == defs_ref) {
                    return Err(error.clone());
                }
                Ok(self.definitions.get(defs_ref))
            }
            None if json_ref.starts_with("http://") || json_ref.starts_with("https://") => Ok(None),
            None => Err(key_error(json_ref)),
        }
    }

    /// `GenerateJsonSchemaHandler.resolve_ref_schema` of the handler a JSON Schema function
    /// gets: the key of the definition `json["$ref"]` names, `None` without a `$ref`; a ref
    /// of no definition raises `LookupError`.
    fn handler_resolve_ref(&self, json: &Object) -> Result<Option<String>, SchemaError> {
        let Some(value) = json.get("$ref") else {
            return Ok(None);
        };
        let (reference, found) = self.definition_of(value)?;
        if found.is_none() {
            return Err(SchemaError::Declaration(
                "LookupError",
                format!(
                    "Could not find a ref for {reference}. Maybe you tried to call \
                     resolve_ref_schema from within a recursive model?"
                ),
            ));
        }
        Ok(self.json_to_defs_refs.get(reference).cloned())
    }

    fn cache_defs_ref_schema(&mut self, core_ref: &str) -> Result<(String, Object), SchemaError> {
        let key = (core_ref.to_owned(), self.mode);
        if let Some(defs_ref) = self.core_to_defs_refs.get(&key) {
            return Ok((defs_ref.clone(), ref_object(&self.core_to_json_refs[&key])));
        }
        let defs_ref = self.defs_ref(core_ref, self.mode);
        let json_ref = format_template(&self.ref_template, &defs_ref)?;
        self.core_to_defs_refs.insert(key.clone(), defs_ref.clone());
        self.core_to_json_refs.insert(key, json_ref.clone());
        self.json_to_defs_refs
            .insert(json_ref.clone(), defs_ref.clone());
        Ok((defs_ref, ref_object(&json_ref)))
    }

    /// `get_defs_ref`: the key of a definition, with the names it may be shortened to.
    fn defs_ref(&mut self, core_ref: &str, mode: Mode) -> String {
        let (without_id, short) = core_ref_names(core_ref);
        let title = mode.title();
        let name = normalize_name(&short);
        let name_mode = format!("{name}-{title}");
        let module_qualname = normalize_name(&without_id);
        let module_qualname_mode = format!("{module_qualname}-{title}");
        let module_qualname_id = normalize_name(core_ref);
        let occurrence = match self.collision_index.get(&module_qualname_id) {
            Some(index) => *index,
            None => {
                let counter = self
                    .collision_counter
                    .entry(module_qualname.clone())
                    .or_insert(0);
                *counter += 1;
                let index = *counter;
                self.collision_index.insert(module_qualname_id, index);
                index
            }
        };
        let occurrence_ref = format!("{module_qualname}__{occurrence}");
        let occurrence_mode = format!("{module_qualname_mode}__{occurrence}");
        let choices = vec![
            name,
            name_mode,
            module_qualname,
            module_qualname_mode,
            occurrence_ref,
            occurrence_mode.clone(),
        ];
        match self
            .prioritized
            .iter_mut()
            .find(|(k, _)| *k == occurrence_mode)
        {
            Some(entry) => entry.1 = choices,
            None => self.prioritized.push((occurrence_mode.clone(), choices)),
        }
        occurrence_mode
    }

    /// `get_json_ref_counts`.
    fn json_ref_counts(&self, json: &Object) -> Result<HashMap<String, usize>, SchemaError> {
        let mut counts = HashMap::new();
        self.add_json_refs_object(json, &mut counts)?;
        Ok(counts)
    }

    fn add_json_refs(
        &self,
        value: &Json,
        counts: &mut HashMap<String, usize>,
    ) -> Result<(), SchemaError> {
        match value {
            Json::Object(object) => self.add_json_refs_object(object, counts),
            Json::Array(items) => {
                for item in items {
                    self.add_json_refs(item, counts)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn add_json_refs_object(
        &self,
        object: &Object,
        counts: &mut HashMap<String, usize>,
    ) -> Result<(), SchemaError> {
        if let Some(reference) = object.get("$ref") {
            let Json::Str(json_ref) = reference else {
                return Ok(());
            };
            let seen = counts.contains_key(json_ref);
            *counts.entry(json_ref.clone()).or_insert(0) += 1;
            if seen {
                return Ok(());
            }
            match self.json_to_defs_refs.get(json_ref) {
                Some(defs_ref) => {
                    if let Some((_, error)) = self.invalid.iter().find(|(k, _)| k == defs_ref) {
                        return Err(error.clone());
                    }
                    match self.definitions.get(defs_ref) {
                        Some(definition) => self.add_json_refs_object(definition, counts)?,
                        None if json_ref.starts_with("http://")
                            || json_ref.starts_with("https://") => {}
                        None => return Err(key_error(defs_ref)),
                    }
                }
                None if json_ref.starts_with("http://") || json_ref.starts_with("https://") => {}
                None => return Err(key_error(json_ref)),
            }
        }
        for (key, value) in object.iter() {
            if key == "examples" && matches!(value, Json::Array(_)) {
                continue;
            }
            self.add_json_refs(value, counts)?;
        }
        Ok(())
    }

    /// `_garbage_collect_definitions`.
    fn garbage_collect(&mut self, json: &Object) -> Result<(), SchemaError> {
        let mut visited: Vec<String> = Vec::new();
        let mut unvisited: Vec<String> = Vec::new();
        all_json_refs(&Json::Object(json.clone()), &mut unvisited);
        while let Some(next) = unvisited.pop() {
            let Some(defs_ref) = self.json_to_defs_refs.get(&next) else {
                if next.starts_with("http://") || next.starts_with("https://") {
                    continue;
                }
                return Err(key_error(&next));
            };
            if visited.contains(defs_ref) {
                continue;
            }
            visited.push(defs_ref.clone());
            let Some(definition) = self.definitions.get(defs_ref) else {
                return Err(key_error(defs_ref));
            };
            all_json_refs(&Json::Object(definition.clone()), &mut unvisited);
        }
        self.definitions.0.retain(|(k, _)| visited.contains(k));
        Ok(())
    }

    /// `_build_definitions_remapping` and `_DefinitionsRemapping.from_prioritized_choices`.
    fn definitions_remapping(&self) -> Result<Remapping, SchemaError> {
        let mut defs_to_json: HashMap<&str, String> = HashMap::new();
        for (_, choices) in &self.prioritized {
            for choice in choices {
                defs_to_json.insert(choice, format_template(&self.ref_template, choice)?);
            }
        }
        let choices_of = |defs_ref: &str| -> Result<&Vec<String>, SchemaError> {
            self.prioritized
                .iter()
                .find(|(k, _)| k == defs_ref)
                .map(|(_, c)| c)
                .ok_or_else(|| key_error(defs_ref))
        };
        let originals: Vec<String> = self.definitions.0.iter().map(|(k, _)| k.clone()).collect();
        let mut copied: Vec<Json> = self
            .definitions
            .0
            .iter()
            .map(|(_, v)| Json::Object(v.clone()))
            .collect();
        // The `$defs` of the previous round: key and position in `copied` (the values are
        // the same objects, changed in place).
        let mut previous: Vec<(String, usize)> = originals.iter().cloned().zip(0..).collect();
        for _ in 0..100 {
            let mut alternatives: Vec<(&str, Vec<usize>)> = Vec::new();
            for (position, original) in originals.iter().enumerate() {
                for alternative in choices_of(original)? {
                    match alternatives.iter_mut().find(|(a, _)| a == alternative) {
                        Some(entry) => entry.1.push(position),
                        None => alternatives.push((alternative, vec![position])),
                    }
                }
            }
            let distinct = |positions: &[usize]| -> usize {
                if positions.len() <= 1 {
                    return positions.len();
                }
                deduplicate(positions.iter().map(|p| copied[*p].clone()).collect()).len()
            };
            let counts: HashMap<&str, usize> = alternatives
                .iter()
                .map(|(alternative, positions)| (*alternative, distinct(positions)))
                .collect();
            let mut defs = HashMap::new();
            let mut json = HashMap::new();
            for original in &originals {
                let choices = choices_of(original)?;
                let Some(index) = choices
                    .iter()
                    .position(|c| counts.get(c.as_str()) == Some(&1))
                else {
                    return Err(SchemaError::Declaration(
                        "StopIteration",
                        "no unambiguous name of a definition".to_owned(),
                    ));
                };
                let remapped = &choices[index];
                defs.insert(original.clone(), remapped.clone());
                for alternative in &choices[index..] {
                    json.insert(
                        defs_to_json[alternative.as_str()].clone(),
                        defs_to_json[remapped.as_str()].clone(),
                    );
                }
            }
            let remapping = Remapping { defs, json };
            let mut current: Vec<(String, usize)> = Vec::new();
            for (position, original) in originals.iter().enumerate() {
                remapping.remap(&mut copied[position])?;
                let key = remapping.defs_ref(original).to_owned();
                match current.iter_mut().find(|(k, _)| *k == key) {
                    Some(entry) => entry.1 = position,
                    None => current.push((key, position)),
                }
            }
            let same = previous.len() == current.len()
                && previous.iter().all(|(key, position)| {
                    current.iter().any(|(k, p)| {
                        k == key && (p == position || py_eq(&copied[*p], &copied[*position]))
                    })
                });
            if same {
                return Ok(remapping);
            }
            previous = current;
        }
        Err(SchemaError::InvalidForJsonSchema(
            "Failed to simplify the JSON schema definitions".to_owned(),
        ))
    }
}

/// `int_schema` and `float_schema`: the bounds, without the infinities.
fn number_schema(type_name: &str, bounds: &NumberBounds) -> Object {
    let mut json = Object::of([("type", Json::str(type_name))]);
    for (key, value) in [
        ("multipleOf", &bounds.multiple_of),
        ("maximum", &bounds.le),
        ("minimum", &bounds.ge),
        ("exclusiveMaximum", &bounds.lt),
        ("exclusiveMinimum", &bounds.gt),
    ] {
        if let Some(value) = value
            && !matches!(value, Json::Float(f) if f.is_infinite())
        {
            json.insert(key, value.clone());
        }
    }
    json
}

fn string_lengths(json: &mut Object, lengths: Lengths) {
    if let Some(min) = lengths.min_length {
        json.insert("minLength", Json::length(min));
    }
    if let Some(max) = lengths.max_length {
        json.insert("maxLength", Json::length(max));
    }
}

fn array_lengths(json: &mut Object, lengths: Lengths) {
    if let Some(min) = lengths.min_length {
        json.insert("minItems", Json::length(min));
    }
    if let Some(max) = lengths.max_length {
        json.insert("maxItems", Json::length(max));
    }
}

/// `literal_schema`.
fn literal_schema(values: &[Value]) -> Result<Object, SchemaError> {
    let expected = values
        .iter()
        .map(|v| to_jsonable(v, true))
        .collect::<Result<Vec<_>, _>>()?;
    let mut json = Object::new();
    if expected.len() == 1 {
        json.insert("const", expected[0].clone());
    } else {
        json.insert("enum", Json::Array(expected.clone()));
    }
    for (type_name, name) in [
        ("str", "string"),
        ("int", "integer"),
        ("float", "number"),
        ("bool", "boolean"),
        ("list", "array"),
        ("NoneType", "null"),
    ] {
        if all_of_type(&expected, type_name) {
            json.insert("type", Json::str(name));
            break;
        }
    }
    Ok(json)
}

/// `field_title_should_be_set`.
fn field_title_should_be_set(item: Item<'_>) -> bool {
    fn schema(node: &Node) -> bool {
        if node.reference.is_some() {
            return false;
        }
        match &node.kind {
            Kind::Default { schema: inner, .. }
            | Kind::Nullable(inner)
            | Kind::Definitions { schema: inner, .. } => schema(inner),
            Kind::DefinitionRef(_) => false,
            _ => node.function_inner().is_none_or(schema),
        }
    }
    match item {
        Item::Field(field) => schema(&field.schema),
        Item::Computed(field) => schema(&field.return_schema),
        Item::Schema(node) => schema(node),
    }
}

/// `_get_all_json_refs`.
fn all_json_refs(item: &Json, refs: &mut Vec<String>) {
    let mut stack: Vec<&Json> = vec![item];
    while let Some(current) = stack.pop() {
        match current {
            Json::Object(object) => {
                for (key, value) in object.iter() {
                    if key == "examples" && matches!(value, Json::Array(_)) {
                        continue;
                    }
                    match value {
                        Json::Str(reference) if key == "$ref" => {
                            if !refs.contains(reference) {
                                refs.push(reference.clone());
                            }
                        }
                        Json::Object(_) => stack.push(value),
                        Json::Array(items) => stack.extend(items.iter()),
                        _ => {}
                    }
                }
            }
            Json::Array(items) => stack.extend(items.iter()),
            _ => {}
        }
    }
}

/// Whether a value holds a NaN: itself, or an item of a tuple, list or set in it.
fn holds_nan(value: &Value) -> bool {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Float(float) if float.is_nan() => return true,
            Value::Tuple(items)
            | Value::List(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => pending.extend(items),
            _ => {}
        }
    }
    false
}

/// `sorted(values)` of values without a NaN: a stable sort by Python's `<`
/// (`try_py_compare`), as `list.sort` compares; `None` where `<` raises `TypeError`
/// (pydantic then keeps the set as it is).
///
/// # Errors
///
/// [`SchemaError::Unsupported`] for another exception of a comparison.
fn py_sorted(items: &[Value]) -> Result<Option<Vec<Value>>, SchemaError> {
    let mut failure: Option<PyErrorValue> = None;
    let mut sorted = items.to_vec();
    // Each comparison asks `b < a` and `a < b`; with no NaN, Python's `<` is a total order on
    // the values `sorted` accepts, so any stable sort gives its result.
    sorted.sort_by(|a, b| {
        if failure.is_some() {
            return std::cmp::Ordering::Equal;
        }
        let less = |x: &Value, y: &Value| try_py_compare(x, y, CompareOp::Lt);
        match (less(a, b), less(b, a)) {
            (Ok(true), _) => std::cmp::Ordering::Less,
            (Ok(false), Ok(true)) => std::cmp::Ordering::Greater,
            (Ok(false), Ok(false)) => std::cmp::Ordering::Equal,
            (Err(error), _) | (_, Err(error)) => {
                failure = Some(error);
                std::cmp::Ordering::Equal
            }
        }
    });
    match failure {
        None => Ok(Some(sorted)),
        Some(error) if error.class == "TypeError" => Ok(None),
        Some(error) => Err(SchemaError::Unsupported(format!(
            "a set default whose sort raises {}: {}",
            error.class, error.message
        ))),
    }
}

/// `sort`: the keys of every dict in order, except below `properties` and `default`.
pub(crate) fn sort(value: &Object, parent_key: Option<&str>) -> Object {
    let mut keys: Vec<&String> = value.keys().collect();
    if !matches!(parent_key, Some("properties" | "default")) {
        keys.sort();
    }
    let mut out = Object::new();
    for key in keys {
        if let Some(item) = value.get(key) {
            out.insert(key.clone(), sort_value(item, Some(key)));
        }
    }
    out
}

fn sort_value(value: &Json, parent_key: Option<&str>) -> Json {
    match value {
        Json::Object(object) => Json::Object(sort(object, parent_key)),
        Json::Array(items) => Json::Array(
            items
                .iter()
                .map(|item| sort_value(item, parent_key))
                .collect(),
        ),
        other => other.clone(),
    }
}
