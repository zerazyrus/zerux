//! The `zerux` command as a program of its own.

mod command;

use std::process::ExitCode;

fn main() -> ExitCode {
    command::run(&command::args()).into()
}
