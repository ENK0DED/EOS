//! Server inputs from the command line and process environment.
//!
//! `config/config.py` projects known CLI arguments into nested settings.
//! The configuration layer still owns precedence, validation, migration and the
//! choice of the actual data and configuration directories.

use eos_commonsettings::logsettings::LOGGING_LEVELS;
use eos_config::config::Inputs;
use eos_http::cli::CliArgs;
use eos_pydantic::value::{Dict, Int, Value};
use std::{env, io, path::PathBuf};

/// Version of the pinned EOS reference used to interpret configuration files.
pub const EOS_VERSION: &str = "0.4.2.dev2612280362093933";
const APP_NAME: &str = "net.akkudoktor.eos";

/// `ConfigEOS` command line source for the server.
pub fn cli_settings(args: CliArgs) -> Dict {
    let mut server = Dict::new();
    if let Some(host) = args.host {
        server.insert(Value::from("host"), Value::from(host));
    }
    if let Some(port) = args.port {
        server.insert(Value::from("port"), Value::Int(Int::from_big(port)));
    }
    if let Some(startup) = args.startup_eosdash {
        server.insert(Value::from("startup_eosdash"), Value::Bool(startup));
    }
    if let Some(user) = args.run_as_user {
        server.insert(Value::from("run_as_user"), Value::from(user));
    }
    if let Some(reload) = args.reload {
        server.insert(Value::from("reload"), Value::Bool(reload));
    }
    let mut settings = Dict::from_str_pairs(vec![("server".into(), Value::Dict(server))]);
    let level = args.log_level.to_ascii_uppercase();
    if LOGGING_LEVELS.contains(&level.as_str()) {
        let logging = Dict::from_str_pairs(vec![("console_level".into(), Value::from(level))]);
        settings.insert(Value::from("logging"), Value::Dict(logging));
    }
    settings
}

fn directory(env: &[(String, String)], name: &str, fallback: &str) -> String {
    let get = |key| {
        env.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty())
    };
    let base = get(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(get("HOME").unwrap_or("~")).join(fallback));
    base.join(APP_NAME).to_string_lossy().into_owned()
}

/// Collect Linux platform paths and the server's environment without requiring
/// UTF-8 in unrelated environment variables.
///
/// # Errors
///
/// Returns an error if the process has no accessible working directory.
pub fn inputs(args: CliArgs) -> io::Result<Inputs> {
    let cwd = env::current_dir()?;
    let environ: Vec<_> = env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let package_root = env::var_os("WATTWERK_PACKAGE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../src/akkudoktoreos")
        });
    let package_root = cwd.join(package_root);
    Ok(Inputs {
        user_data_dir: directory(&environ, "XDG_DATA_HOME", ".local/share"),
        user_config_dir: directory(&environ, "XDG_CONFIG_HOME", ".config"),
        environ,
        cwd,
        version: EOS_VERSION.to_owned(),
        package_root: package_root
            .canonicalize()
            .unwrap_or(package_root)
            .to_string_lossy()
            .into_owned(),
        cli: cli_settings(args),
    })
}

/// Locate an explicitly configured or locally built Wattwerk web application.
/// Explicit paths are checked by the dashboard loader, including a missing directory.
pub fn web_root() -> Option<PathBuf> {
    if let Some(path) = env::var_os("WATTWERK_WEB_ROOT") {
        return (!path.is_empty()).then(|| PathBuf::from(path));
    }
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../web/dist");
    built.join("index.html").is_file().then_some(built)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eos_config::base::attr;
    use eos_http::cli::{Terminal, cli_parse_args};

    fn parse(args: &[&str]) -> Dict {
        let args = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (parsed, _) = cli_parse_args("wattwerk", &args, &Terminal::of_process()).unwrap();
        cli_settings(parsed)
    }

    #[test]
    fn cli_sets_only_explicit_options() {
        let settings = parse(&[]);
        assert!(settings.get_str("logging").is_none());
        let server = settings.get_str("server").unwrap();
        assert!(attr(server, "host").is_none());
        assert!(attr(server, "port").is_none());
        assert!(attr(server, "reload").is_none());
        let settings = parse(&[
            "--host",
            "localhost",
            "--port",
            "8510",
            "--log-level",
            "debug",
            "--reload",
            "true",
            "--startup_eosdash",
            "false",
        ]);
        let server = settings.get_str("server").unwrap();
        assert_eq!(attr(server, "host").unwrap().str(), "localhost");
        assert_eq!(attr(server, "port").unwrap().str(), "8510");
        assert!(matches!(attr(server, "reload"), Some(Value::Bool(true))));
        assert!(matches!(
            attr(server, "startup_eosdash"),
            Some(Value::Bool(false))
        ));
        assert_eq!(
            attr(settings.get_str("logging").unwrap(), "console_level")
                .unwrap()
                .str(),
            "DEBUG"
        );
    }

    #[test]
    fn user_directories_follow_xdg() {
        let env = [
            ("HOME".into(), "/home/test".into()),
            ("XDG_DATA_HOME".into(), "/var/data".into()),
        ];
        assert_eq!(
            directory(&env, "XDG_DATA_HOME", ".local/share"),
            "/var/data/net.akkudoktor.eos"
        );
        assert_eq!(
            directory(&env, "XDG_CONFIG_HOME", ".config"),
            "/home/test/.config/net.akkudoktor.eos"
        );
    }
}
