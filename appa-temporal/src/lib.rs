//! `appa temporal`: the temporal plugin's two entry points, served by the `appa` executable so
//! the plugin ships with every runtime. It enforces rules over time and over the calls it
//! recorded, which the engine cannot state because it reads no clock:
//!
//! - **recency**: a call of a tool needs a successful call of another within a window, with
//!   chosen arguments equal;
//! - **rate**: at most N calls of a tool within a window;
//! - **total**: the sum of one argument over a tool's calls within a window stays at most K;
//! - **calendar**: a call runs only on chosen weekdays, hours and dates, in a chosen zone.
//!
//! As an Annotator it answers a call a rule forbids with `requires.attention = ["blocked"]`,
//! so the policy declares it with `marks = ["blocked"]`. As a recorder it stores each released
//! call and its outcome. `temporal.toml` beside this crate documents the configuration.
//!
//! - `annotate` reads one annotation consult on stdin and writes its answer.
//! - `record` reads one recorder delivery on stdin and writes its acknowledgement.
//!
//! Each takes `--config <temporal.toml>`.

mod amount;
mod annotate;
mod config;
mod judge;
mod record;
mod store;

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

/// Run one entry point: `arguments` are what follows `appa temporal`.
pub fn run(arguments: impl IntoIterator<Item = String>) -> ExitCode {
    let arguments: Vec<String> = arguments.into_iter().collect();
    let [command, flag, path] = arguments.as_slice() else {
        eprintln!("usage: appa temporal annotate|record --config <temporal.toml>");
        return ExitCode::from(2);
    };
    if flag != "--config" {
        eprintln!("appa temporal: unknown argument {flag:?}");
        return ExitCode::from(2);
    }
    let outcome = config::Config::load(&PathBuf::from(path)).and_then(|config| match command.as_str() {
        "annotate" => answer(|request| annotate::annotate(&config, request)),
        "record" => answer(|delivery| record::record(&config, delivery)),
        other => Err(format!("unknown command {other:?}")),
    });
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("appa temporal: {error}");
            ExitCode::FAILURE
        }
    }
}

/// One JSON request on stdin, one JSON answer on stdout. A refusal exits non-zero, which the
/// runtime reads as no answer: the call does not run, or the delivery is retried.
fn answer(handle: impl FnOnce(&serde_json::Value) -> Result<serde_json::Value, String>) -> Result<(), String> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| error.to_string())?;
    let request: serde_json::Value = serde_json::from_str(&input).map_err(|error| error.to_string())?;
    println!("{}", handle(&request)?);
    Ok(())
}
