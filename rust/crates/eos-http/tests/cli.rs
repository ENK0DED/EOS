//! Replays the golden case of `parity/targets/restcli.py`: `cli_parse_args` of
//! `server/rest/cli.py` (argparse's `parse_known_args`) with its exits, help and layout.

use eos_http::cli::{Terminal, cli_parse_args};
use eos_parity::{Case, Error, Report, Value as Golden};

fn text(value: &Golden) -> String {
    match value {
        Golden::Str(text) => text.clone(),
        other => panic!("not a str: {}", other.describe()),
    }
}

#[test]
fn command_line() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("http/cli/cli_parse_args")?.calls {
        let argv: Vec<String> = match call.arg("argv")? {
            Golden::List(items) => items.iter().map(text).collect(),
            other => panic!("not a list: {}", other.describe()),
        };
        let columns = match call.arg("columns")? {
            Golden::Null => None,
            value => Some(text(value)),
        };
        // The recorder sets LINES and makes stdout no terminal.
        let terminal = Terminal {
            columns,
            lines: Some("24".to_owned()),
            stdout_columns: None,
        };
        let result = match cli_parse_args(&text(call.arg("argv0")?), &argv, &terminal) {
            Ok((args, unknown)) => Golden::map([
                (
                    "args",
                    Golden::map(
                        args.values()
                            .into_iter()
                            .map(|(name, value)| (name.to_owned(), Golden::Str(value.repr()))),
                    ),
                ),
                (
                    "unknown",
                    Golden::List(unknown.into_iter().map(Golden::Str).collect()),
                ),
            ]),
            Err(exit) => Golden::map([
                ("exit", Golden::Int(i64::from(exit.status))),
                ("stdout", Golden::Str(exit.stdout)),
                ("stderr", Golden::Str(exit.stderr)),
            ]),
        };
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}
