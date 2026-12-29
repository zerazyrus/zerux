//! `zerux pms ...`: CloudGO PMS from a terminal, with the account connected in the app.

mod cli;
mod flags;
mod format;
mod pms;

use std::io::{IsTerminal, Read};

use clap::Parser;

use crate::cli::PmsArgs;
use crate::flags::{CliError, Input};

/// What an agent reads before it uses the commands.
pub const GUIDE: &str = include_str!("guide.md");

fn read_stdin() -> Result<Vec<u8>, CliError> {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(CliError::invalid("stdin body requested but stdin is a TTY"));
    }
    let mut bytes = Vec::new();
    stdin.read_to_end(&mut bytes).map_err(|e| CliError::invalid(format!("Could not read stdin: {e}")))?;
    Ok(bytes)
}

/// Does what `args`, `pms` first, ask; the exit code.
pub fn run(args: &[String], service: impl FnOnce() -> std::io::Result<zerux_pms::Service>) -> u8 {
    if args.get(1).is_some_and(|arg| arg == "guide") {
        print!("{GUIDE}");
        return 0;
    }
    let args = match PmsArgs::try_parse_from(args) {
        Ok(args) => args,
        Err(error) => {
            let _ = error.print();
            return u8::from(error.use_stderr());
        }
    };
    // The keyring is asked from a thread that blocks while this one runs the asking.
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
    let cwd = std::env::current_dir().unwrap_or_default();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut stdin = read_stdin;
    let mut input = Input { cwd: &cwd, today: &today, stdin: &mut stdin };
    let (mut out, mut err) = (std::io::stdout().lock(), std::io::stderr().lock());
    let mut output = pms::Output { json: args.json, out: &mut out, err: &mut err };
    runtime.block_on(pms::execute(&args, &mut input, service, &mut output))
}
