// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Native Rust entrypoints for Puritanical hot-path hooks (`compress-output`,
//! `run`, and shared `config`).

pub mod compress;
pub mod config;
pub mod run;

use crate::hooks::config::Env;
use std::io::{Read, Write};
use std::path::Path;

pub const HOOK_USAGE: &str = "usage: puritanical-tools hook <compress-output|run> [args...]";

fn read_stdin_lossy(mut stdin: impl Read) -> String {
    let mut bytes = Vec::new();
    let _ = stdin.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Dispatches `puritanical-tools hook <subcommand> ...`.
pub fn dispatch(
    args: &[String],
    exe_path: &Path,
    raw_env: &Env,
    stdin: impl Read,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> i32 {
    let Some((sub, rest)) = args.split_first() else {
        let _ = writeln!(stderr, "{HOOK_USAGE}");
        return 2;
    };
    match sub.as_str() {
        "compress-output" => {
            let input = read_stdin_lossy(stdin);
            let env = config::alias_old_env(raw_env.clone());
            if let Some(out) = compress::handle_hook_stdin(&input, &env) {
                let _ = stdout
                    .write_all(out.as_bytes())
                    .and_then(|()| stdout.flush());
            }
            0
        }
        "run" => dispatch_run(rest, exe_path, raw_env, stdin, stdout, stderr),
        _ => {
            let _ = writeln!(stderr, "{HOOK_USAGE}");
            2
        }
    }
}

fn dispatch_run(
    rest: &[String],
    exe_path: &Path,
    raw_env: &Env,
    stdin: impl Read,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> i32 {
    if let Some(dash) = rest.iter().position(|a| a == "--")
        && rest.len() > dash + 1
    {
        let state_dir =
            (dash >= 2 && rest[0] == "--state-dir").then(|| Path::new(rest[1].as_str()));
        return run::run_wrapped(&rest[dash + 1..], state_dir, raw_env, stdout, stderr);
    }
    let input = read_stdin_lossy(stdin);
    if rest.first().map(String::as_str) == Some("--antigravity") {
        let ans = run::antigravity_answer(&input, exe_path, raw_env, cfg!(windows));
        let _ = stdout
            .write_all(ans.as_bytes())
            .and_then(|()| stdout.flush());
        return 0;
    }
    if let Some(out) = run::claude_hook(&input, exe_path, raw_env, cfg!(windows)) {
        let _ = stdout
            .write_all(out.as_bytes())
            .and_then(|()| stdout.flush());
    }
    0
}
