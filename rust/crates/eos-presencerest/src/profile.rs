//! `server/rest/profile.py` and the shared `get_profile_store()` service.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use eos_commonsettings::runtime;
use eos_config::{
    base::attr,
    classes::Sections,
    config::{ConfigEos, Inputs},
    devices::devices_using_profile,
};
use eos_devsettings::{
    profile::{
        BatteryProfile, BatteryProfileStore, CurveFactory, InverterProfile, InverterProfileStore,
        ProfileError,
    },
    profileadapter::{EosProfileStore, PrecomputedCurveFactory},
};
use eos_http::{
    params::Arguments,
    problem::{EosProblem, Exception, Raised},
};
use eos_numeric::PyException;
use eos_profile::{
    Error,
    profilestore::{DocumentType, ProfileStore, ProfileTypes},
};
use eos_pydantic::{model::model_validate, value::Value};

use crate::{State, argument, dump, raised, schema, text};

/// Configuration's device adapters and REST use the same compiled cache. Switching
/// data folders replaces that cache on the next access, like Sections::live.
pub struct Profiles {
    cwd: PathBuf,
    package: PathBuf,
    default_folder: PathBuf,
    active: Mutex<Option<(PathBuf, Arc<EosProfileStore>)>>,
}

impl Profiles {
    /// Attach both device profile adapters before ConfigEos::new. Keep the return
    /// value on the worker for REST reads and writes.
    #[must_use]
    pub fn install(inputs: &Inputs, sections: &mut Sections) -> Arc<Self> {
        let shared = Arc::new(Self {
            cwd: inputs.cwd.clone(),
            package: inputs.package_root.clone().into(),
            default_folder: inputs.user_data_dir.clone().into(),
            active: Mutex::new(None),
        });
        sections.battery_profiles = shared.clone();
        sections.inverter_profiles = shared.clone();
        shared
    }

    fn current(&self) -> Arc<EosProfileStore> {
        let path = runtime::current()
            .config
            .as_ref()
            .and_then(|config| config.data_folder_path())
            .unwrap_or_else(|| self.default_folder.clone());
        let folder = self.cwd.join(path);
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((current, store)) = &*active
            && *current == folder
        {
            return store.clone();
        }
        let store = Arc::new(EosProfileStore::new(Arc::new(ProfileStore::new(
            &folder,
            &self.package,
        ))));
        *active = Some((folder, store.clone()));
        store
    }
}

impl BatteryProfileStore for Profiles {
    fn get(&self, name: &str) -> Result<Arc<dyn BatteryProfile>, ProfileError> {
        BatteryProfileStore::get(self.current().as_ref(), name)
    }
}
impl InverterProfileStore for Profiles {
    fn get(&self, name: &str) -> Result<Arc<InverterProfile>, ProfileError> {
        InverterProfileStore::get(self.current().as_ref(), name)
    }
    fn curves(&self) -> &dyn CurveFactory {
        &PrecomputedCurveFactory
    }
}

fn unexpected(e: Error) -> Raised {
    Raised::other(e.class_name(), &e.to_string())
}

fn failure(e: Error, operation: &str, kind: &str, name: &str) -> Raised {
    let detail = e.to_string();
    let class = e.class_name();
    let (status, title) = match (operation, class) {
        ("delete", "PermissionError") => (409, "Profile delete refused"),
        ("delete" | "retrieval", "FileNotFoundError") => (404, "Profile not found"),
        (_, "ValueError" | "ValidationError" | "UnicodeDecodeError" | "JSONDecodeError") => {
            return EosProblem::new(422, &format!("Profile {operation} failed"), &detail).into();
        }
        (
            "save",
            "OSError"
            | "FileNotFoundError"
            | "FileExistsError"
            | "PermissionError"
            | "NotADirectoryError"
            | "IsADirectoryError"
            | "BlockingIOError"
            | "InterruptedError"
            | "BrokenPipeError"
            | "ChildProcessError"
            | "ConnectionAbortedError"
            | "ConnectionRefusedError"
            | "ConnectionResetError"
            | "ProcessLookupError"
            | "TimeoutError",
        ) => {
            let mut problem = EosProblem::new(
                500,
                "Profile save failed",
                &format!("Cannot save {kind} profile '{name}': {detail}"),
            );
            problem.cause = Some(Exception::new(class, &detail));
            return problem.into();
        }
        _ => return unexpected(e),
    };
    EosProblem::new(status, title, &detail).into()
}

fn entry(store: &ProfileStore, ty: DocumentType, name: &str) -> Result<Option<Value>, Raised> {
    Ok(store
        .list_profiles(ty)
        .map_err(unexpected)?
        .into_iter()
        .find(|v| attr(v, "name").and_then(Value::as_str_like) == Some(name)))
}

fn delete(
    store: &ProfileStore,
    config: &ConfigEos,
    ty: DocumentType,
    name: &str,
) -> Result<Value, Raised> {
    let kind = ty.kind();
    if let Some(existing) = entry(store, ty, name)?
        && matches!(attr(&existing, "packaged"), Some(Value::Bool(false)))
    {
        let Some(Value::Model(devices)) = config.section("devices") else {
            return Err(Raised::other("AttributeError", "Missing device settings"));
        };
        let users = devices_using_profile(
            devices,
            &|device, kind, name| {
                Ok(device
                    .get(&format!("{kind}_profile"))
                    .and_then(Value::as_str_like)
                    == Some(name))
            },
            kind,
            name,
        )
        .map_err(raised)?;
        if !users.is_empty() {
            let detail = format!(
                "The {kind} profile '{name}' is used by {} and has no packaged profile to revert to. \
                 Select another profile for these devices first.",
                users.join(", ")
            );
            return Err(EosProblem::new(409, "Profile in use", &detail).into());
        }
    }
    let removed = store
        .delete(ty, name)
        .map_err(|e| failure(e, "delete", kind, name))?;
    eos_log::debug!("devices.profile.profilestore", "{}", removed.log);
    Ok(entry(store, ty, name)?.unwrap_or(Value::None))
}

pub(crate) fn handle(endpoint: &str, args: &Arguments, state: &State<'_>) -> Result<Value, Raised> {
    if endpoint == "get_profile_kinds" {
        return Ok(Value::List(ProfileTypes::default().profile_kinds()));
    }
    let kind = text(args, "kind")?;
    let ty = [DocumentType::Battery, DocumentType::Inverter]
        .into_iter()
        .find(|ty| ty.kind() == kind)
        .ok_or_else(|| {
            EosProblem::new(
                404,
                "Unknown profile kind",
                &format!("Unknown profile kind '{kind}'."),
            )
        })?;
    if endpoint == "get_profile_schema" {
        return schema::document(ty);
    }
    let adapter = state.profiles.current();
    let store = adapter.store();
    if endpoint == "get_profiles" {
        return store.list_profiles(ty).map(Value::List).map_err(unexpected);
    }
    let name = text(args, "name")?;
    match endpoint {
        "get_profile" => dump(
            &store
                .load(ty, name)
                .map_err(|e| failure(e, "retrieval", kind, name))?,
        ),
        "put_profile" => {
            let document = model_validate(ty.class(), argument(args, "document")?, None)
                .map_err(|e| failure(e.into(), "save", kind, name))?;
            let saved = store
                .save(name, &document)
                .map_err(|e| failure(e, "save", kind, name))?;
            eos_log::debug!("devices.profile.profilestore", "{}", saved.log);
            dump(&document)
        }
        "delete_profile" => delete(store, state.config, ty, name),
        _ => Err(Raised::other("KeyError", endpoint)),
    }
}
