//! What the JSON Schema reads from Python that `eos-pydantic` does not declare.
//!
//! A JSON Schema names each model and enum by its `__module__` and `__qualname__` (the
//! names of `$defs` and their collisions), describes it by its docstring (`__doc__`), and
//! takes the schema of a type of another package from its `__get_pydantic_core_schema__`.
//! A model class declares these facts itself (`ModelBuilder::module`, `qualname`, `doc`);
//! an enum class does not, so the [`Registry`] holds them for the enums of one program.
//! It also holds the schema hooks of the types of other packages, and the cleaned core
//! schema of each class once built (pydantic's `__pydantic_core_schema__`).

use std::sync::{Arc, Mutex, PoisonError};
use std::thread::ThreadId;

use eos_pydantic::ext::PathType;
use eos_pydantic::schema::{ExtType, FieldSerializer, ModelClass, Type};
use eos_pydantic::value::EnumClass;

use crate::core::{JsFunction, Kind, Node, Ser, Session, WhenUsed};
use crate::depth;
use crate::error::SchemaError;
use crate::json::{Json, Object};

/// The facts of an enum class that the JSON Schema reads, which `EnumClass` does not
/// declare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassInfo {
    /// `__module__`.
    pub module: String,
    /// `__qualname__`.
    pub qualname: String,
    /// `__doc__`: `None` for a class without a docstring.
    pub doc: Option<String>,
}

impl ClassInfo {
    /// The facts of a class.
    #[must_use]
    pub fn new(module: &str, qualname: &str, doc: Option<&str>) -> Self {
        Self {
            module: module.to_owned(),
            qualname: qualname.to_owned(),
            doc: doc.map(str::to_owned),
        }
    }
}

/// A registered model: the class, the id that stands for its `id(cls)`, and the return
/// types of field serializers that name their own class or a class declared after it.
pub struct ModelEntry {
    pub(crate) class: Arc<ModelClass>,
    pub(crate) id: usize,
    recursive_returns: Vec<(String, Type)>,
}

/// `__module__` of a class: the declared one, else that of the script that runs
/// (`ModelClass::repr`).
fn module_of(class: &ModelClass) -> &str {
    class.module.as_deref().unwrap_or("__main__")
}

impl ModelEntry {
    /// The core `ref` of the class (`model_type_ref`): `module.qualname:id`, and for a
    /// parametrized generic class (`Base[Rec]`) the module, qualified name and id of its
    /// origin followed by its arguments, `[Rec:id]` (`_args_ref`). The id stands for
    /// `id(cls)`, an address in Python: it only keeps two classes apart. The arguments are
    /// read from the class name (pydantic names it `Base[Rec]`, each argument as
    /// `display_as_type` writes it, joined with `", "`); the id of the class stands for the
    /// id of each argument.
    pub(crate) fn core_ref(&self) -> String {
        let class = &self.class;
        let Some(origin) = &class.generic_origin else {
            return format!(
                "{}.{}:{}",
                module_of(class),
                class.qualified_name(),
                self.id
            );
        };
        let args = class
            .name
            .strip_prefix(origin.name.as_str())
            .and_then(|rest| rest.strip_prefix('['))
            .and_then(|rest| rest.strip_suffix(']'))
            .map(split_type_args)
            .unwrap_or_default();
        let args = args
            .iter()
            .map(|arg| format!("{arg}:{}", self.id))
            .collect::<Vec<_>>();
        let args = if args.is_empty() {
            String::new()
        } else {
            format!("[{}]", args.join(","))
        };
        format!(
            "{}.{}:{}{args}",
            module_of(origin),
            origin.qualified_name(),
            self.id
        )
    }

    /// `__doc__`.
    pub(crate) fn doc(&self) -> Option<&str> {
        self.class.doc.as_deref()
    }

    /// The field serializer of a field (or computed field): the last one defined whose
    /// fields name it or `'*'` (`filter_field_decorator_info_by_field`, then
    /// `serializers[-1]`).
    pub(crate) fn field_serializer(&self, field: &str) -> Option<&FieldSerializer> {
        self.class
            .field_serializers
            .iter()
            .rev()
            .find(|s| s.fields.iter().any(|f| f == field || f == "*"))
    }

    /// The return type of the field serializer of a field: the one it declares
    /// (`FieldSerializer::return_type`), else the one registered by its function name
    /// ([`Registry::model_with_recursive_serializers`]).
    pub(crate) fn serializer_return(&self, field: &str) -> Option<&Type> {
        let serializer = self.field_serializer(field)?;
        serializer.return_type.as_ref().or_else(|| {
            self.recursive_returns
                .iter()
                .find(|(name, _)| *name == serializer.name)
                .map(|(_, return_type)| return_type)
        })
    }

    /// `cls.__name__`.
    pub(crate) fn name(&self) -> &str {
        &self.class.name
    }
}

/// The arguments of a parametrized class name (`int, dict[str, int]`), split at the commas
/// outside brackets and quotes.
fn split_type_args(text: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let (mut depth, mut quote, mut escaped, mut start) = (0_usize, None, false, 0);
    for (index, character) in text.char_indices() {
        if let Some(open) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == open {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                args.push(text[start..index].trim_start());
                start = index + 1;
            }
            _ => {}
        }
    }
    args.push(text[start..].trim_start());
    args
}

/// The core schema of a type of another package (its `__get_pydantic_core_schema__`).
pub type ExtHook = Arc<dyn Fn() -> Node + Send + Sync>;

/// The classes of a program, with the facts the JSON Schema reads, the schema hooks of
/// the types of other packages, and the cleaned core schema of each class once built.
pub struct Registry {
    models: Vec<Arc<ModelEntry>>,
    enums: Vec<(Arc<EnumClass>, ClassInfo, usize)>,
    ext: Vec<(String, ExtHook)>,
    cache: Mutex<Vec<(usize, Node, usize)>>,
    building: Mutex<Vec<(ThreadId, usize)>>,
    next_id: usize,
}

/// A class whose schema a thread builds, taken off the list when the building ends.
struct Building<'r> {
    registry: &'r Registry,
    id: usize,
}

impl Drop for Building<'_> {
    fn drop(&mut self) {
        let mut building = self
            .registry
            .building
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let this = (std::thread::current().id(), self.id);
        if let Some(position) = building.iter().rposition(|entry| *entry == this) {
            building.remove(position);
        }
    }
}

impl std::default::Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Registry {
    /// A registry with the hooks of `Path` and `UUID` (the types `eos_pydantic::ext` and
    /// `eos_pydantic::uuid` add).
    #[must_use]
    pub fn new() -> Self {
        let mut registry = Self {
            models: Vec::new(),
            enums: Vec::new(),
            ext: Vec::new(),
            cache: Mutex::new(Vec::new()),
            building: Mutex::new(Vec::new()),
            next_id: 1,
        };
        registry.ext("Path", Arc::new(path_schema));
        registry.ext("UUID", Arc::new(|| Node::new(Kind::Uuid)));
        registry
    }

    /// Registers a model class.
    pub fn model(&mut self, class: &Arc<ModelClass>) -> &mut Self {
        self.model_with_recursive_serializers(class, Vec::new())
    }

    /// Registers a model class with the return types of field serializers that name the
    /// class itself or a class declared after it, by the serializer's function name.
    ///
    /// `FieldSerializer::return_type` cannot hold such a type: `eos-pydantic`'s `Type` has
    /// no forward or self reference (an `Arc` cannot refer to the class it is part of), as
    /// no model of EOS is recursive. A return type the serializer declares itself comes
    /// first.
    pub fn model_with_recursive_serializers(
        &mut self,
        class: &Arc<ModelClass>,
        recursive_returns: Vec<(String, Type)>,
    ) -> &mut Self {
        let id = self.next_id;
        self.next_id += 1;
        self.models.push(Arc::new(ModelEntry {
            class: Arc::clone(class),
            id,
            recursive_returns,
        }));
        self
    }

    /// Registers an enum class.
    pub fn enum_class(&mut self, class: &Arc<EnumClass>, info: ClassInfo) -> &mut Self {
        let id = self.next_id;
        self.next_id += 1;
        self.enums.push((Arc::clone(class), info, id));
        self
    }

    /// Registers the core schema of a type of another package by the name of its
    /// `ExtType` (`Path`, `UUID`, the date types of `eos-pydantic-time`).
    pub fn ext(&mut self, name: &str, hook: ExtHook) -> &mut Self {
        self.ext.retain(|(n, _)| n != name);
        self.ext.push((name.to_owned(), hook));
        self
    }

    pub(crate) fn model_entry(
        &self,
        class: &Arc<ModelClass>,
    ) -> Result<Arc<ModelEntry>, SchemaError> {
        self.models
            .iter()
            .find(|entry| Arc::ptr_eq(&entry.class, class))
            .cloned()
            .ok_or_else(|| SchemaError::MissingClassInfo(class.name.clone()))
    }

    pub(crate) fn enum_info(
        &self,
        class: &Arc<EnumClass>,
    ) -> Result<(&ClassInfo, usize), SchemaError> {
        self.enums
            .iter()
            .find(|(c, _, _)| Arc::ptr_eq(c, class))
            .map(|(_, info, id)| (info, *id))
            .ok_or_else(|| SchemaError::MissingClassInfo(class.name.clone()))
    }

    pub(crate) fn ext_schema(&self, name: &str) -> Result<Node, SchemaError> {
        self.ext
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, hook)| hook())
            .ok_or_else(|| {
                SchemaError::Unsupported(format!("the type {name}: no JSON Schema hook"))
            })
    }

    /// The cleaned core schema of a class (`__pydantic_core_schema__`), built once.
    ///
    /// The class counts [`depth::CLASS_UNITS`] levels of nesting, and its schema the
    /// levels it was built through: a schema built before counts them again where it is
    /// used.
    pub(crate) fn class_schema(&self, entry: &Arc<ModelEntry>) -> Result<Node, SchemaError> {
        let cached = self
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(id, _, _)| *id == entry.id)
            .map(|(_, node, levels)| (node.clone(), *levels));
        if let Some((node, levels)) = cached {
            depth::reach(depth::CLASS_UNITS + levels)?;
            return Ok(node);
        }
        let _level = depth::descend(depth::CLASS_UNITS)?;
        let _building = self.start_building(entry.id);
        let (built, levels) = depth::measure(|| {
            let mut session = Session::new(self, entry.class.config.clone());
            let reference = session.class_schema(entry)?;
            session.finalize(&reference)
        });
        let node = built?;
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((entry.id, node.clone(), levels));
        Ok(node)
    }

    /// Notes that this thread builds the schema of a class, until the guard is dropped.
    fn start_building(&self, id: usize) -> Building<'_> {
        self.building
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((std::thread::current().id(), id));
        Building { registry: self, id }
    }

    /// Whether this thread builds the schema of a class: the classes pydantic's
    /// `get_schema_or_ref` finds in its `_recursively_seen`.
    pub(crate) fn is_building(&self, id: usize) -> bool {
        let this = (std::thread::current().id(), id);
        self.building
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&this)
    }

    /// The cleaned core schema of a registered class.
    ///
    /// # Errors
    ///
    /// [`SchemaError::MissingClassInfo`] for a class or enum the registry does not hold; the
    /// errors of [`crate::SchemaError`] for a declaration the port refuses.
    pub fn core_schema(&self, class: &Arc<ModelClass>) -> Result<Node, SchemaError> {
        depth::on_own_stack(|| self.class_schema(&self.model_entry(class)?))
    }
}

/// `_path_schema(Path, Any)`: a lax-or-strict schema of strings with
/// `{'format': 'path'}` from its JSON Schema function.
#[must_use]
pub fn path_schema() -> Node {
    let instance = || {
        Node::new(Kind::JsonOrPython {
            json: Box::new(Node::after(Node::str())),
            python: Box::new(Node::new(Kind::IsInstance(PathType.class_repr()))),
        })
    };
    let lax = Node::new(Kind::Union(vec![instance(), Node::after(Node::str())]));
    Node::new(Kind::LaxOrStrict {
        lax: Box::new(lax),
        strict_schema: Box::new(instance()),
        strict: false,
    })
    .with_serialization(Ser::FunctionPlain {
        return_schema: None,
        info_arg: true,
        when_used: WhenUsed::Always,
        function: None,
    })
    .with_js_function(JsFunction::AddKeys(Object::of([(
        "format",
        Json::str("path"),
    )])))
}
