//! Plays AI Battles for the policy trainer over stdin and stdout.

use std::{path::PathBuf, process::ExitCode};

use top_down_2d_rts_prototype_nano_swarm::{brush_policy::worker, tuning};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut tuning_file = tuning::default_path();
    while let Some(argument) = args.next() {
        match (argument.as_str(), args.next()) {
            ("--tuning-file", Some(path)) => tuning_file = PathBuf::from(path),
            _ => {
                eprintln!("Usage: policy-worker [--tuning-file <PATH>]");
                return ExitCode::from(2);
            }
        }
    }
    match worker::run(&tuning_file) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("policy-worker: {error:#}");
            ExitCode::FAILURE
        }
    }
}
