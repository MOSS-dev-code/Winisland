// Modified by MOSS-dev-code, 2026-12;
#![windows_subsystem = "windows"]

mod archive;
mod args;
mod crypto;
mod download;
mod failure;
mod fsutil;
mod install;
mod manifest;
mod net;
mod report;
mod sign;
mod state;
mod update;
mod win32;

use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let code = match args::parse(raw) {
        Ok(args::Parsed::Sign(sign_args)) => sign::run(&sign_args),
        Ok(args::Parsed::Update(update_args)) => update::run(update_args),
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "WinIslandUpdater: {message}");
            2
        }
    };
    ExitCode::from(code)
}
