//! REST routes of `server/rest/presence.py` and `server/rest/profile.py`.
//! Install the profile store before constructing ConfigEos, then register the EMS
//! presence history once on the worker's prediction registry.

mod presence;
mod profile;
mod schema;

use std::sync::{Arc, Mutex};

use eos_config::config::ConfigEos;
use eos_http::{
    app::{HandlerResult, Reply, ResponseModel},
    encode::render_reply,
    eosroutes::RouteRow,
    params::{Arguments, Default as ParamDefault, Location, Param, Signature},
    problem::Raised,
    request::Request,
};
use eos_profile::profilestore::profile_entry;
use eos_pydantic::{
    adapter::TypeAdapter,
    schema::Type,
    serialize::model_dump_json_mode,
    value::{PyErrorValue, Value},
};
use eos_thermal::{presencehistory::PresenceHistory, thermalabsences::absence_input};

pub use presence::{
    PresenceFit, absence_summary, open_fixture_store, register, register_with_status,
};
pub use profile::Profiles;

/// Borrowed services of a single worker request.
pub struct State<'a> {
    /// Live settings and device references.
    pub config: &'a ConfigEos,
    /// The same registry installed in the device settings by [Profiles::install].
    pub profiles: &'a Profiles,
    /// The EMS history even when the provider is disabled. None if unavailable.
    pub presence: Option<&'a Mutex<PresenceHistory>>,
}

fn raised(error: PyErrorValue) -> Raised {
    Raised::other(&error.class, &error.message)
}

fn dump(value: &Value) -> Result<Value, Raised> {
    model_dump_json_mode(value, &Default::default()).map_err(|e| Raised::other(e.class, &e.message))
}

fn argument<'a>(args: &'a Arguments, name: &str) -> Result<&'a Value, Raised> {
    args.get(name)
        .ok_or_else(|| Raised::other("KeyError", name))
}

fn text<'a>(args: &'a Arguments, name: &str) -> Result<&'a str, Raised> {
    argument(args, name)?
        .as_str_like()
        .ok_or_else(|| Raised::other("TypeError", name))
}

/// Validate and run one matched presence or profile operation. Includes FastAPI's
/// typed response serialization and leaves problem rendering to the HTTP layer.
pub fn handle(row: &RouteRow, request: Request, state: &mut State<'_>) -> HandlerResult {
    let object = Type::dict(Type::Str, Type::Any);
    let mut signature = Signature::new(row.1);
    for name in ["kind", "name", "ident"] {
        if row.1.contains(&format!("{{{name}}}")) {
            signature = signature.param(
                Param::new(Location::Path, name, &Type::Str, ParamDefault::Required)
                    .map_err(raised)?,
            );
        }
    }
    if row.4 {
        let (name, ty) = match row.2 {
            "put_profile" => ("document", object.clone()),
            "post_absence" | "put_absence" => ("body", Type::Model(absence_input().clone())),
            _ => return Err(Raised::other("KeyError", row.2)),
        };
        signature = signature
            .body(Param::new(Location::Query, name, &ty, ParamDefault::Required).map_err(raised)?);
    }
    let args = signature.solve(&request)?;
    let value = if row.1.starts_with("/v1/profile") {
        state
            .config
            .scoped(|| profile::handle(row.2, &args, state))?
    } else {
        presence::handle(row.2, &args, state)?
    };
    let ty = match row.2 {
        "get_profile_kinds" => Type::list(Type::Str),
        "get_profiles" => Type::list(Type::Model(profile_entry().clone())),
        "delete_profile" => Type::optional(Type::Model(profile_entry().clone())),
        _ => object,
    };
    let adapter = TypeAdapter::try_new(&ty).map_err(raised)?;
    let model = ResponseModel::Model(Arc::new(adapter), Arc::new(ty));
    render_reply(
        Reply::Content(value),
        &model,
        &format!("{} {}", row.0, row.1),
    )
    .map(Reply::Response)
}
