// SPDX-License-Identifier: Apache-2.0

use puritanical_tools::{Ctx, hooks, js, mcp, run, stream};
use std::ffi::OsString;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::process::ExitCode;

/// The repository root: the parent of this crate, or `PURITANICAL_ROOT`.
fn root() -> PathBuf {
    std::env::var_os("PURITANICAL_ROOT").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."),
        PathBuf::from,
    )
}

fn run_hook(argv0: Option<OsString>, args: &[OsString]) -> ExitCode {
    let exe = hooks::resolve_launcher(std::env::current_exe().ok(), argv0);
    let env = hooks::config::raw_process_env();
    let (stdin, stdout, stderr) = (std::io::stdin(), std::io::stdout(), std::io::stderr());
    let code = hooks::dispatch(
        args,
        exe.as_deref(),
        &env,
        stdin.lock(),
        &mut stdout.lock(),
        &mut stderr.lock(),
    );
    #[cfg(windows)]
    if code != 0 {
        std::process::exit(code);
    }
    ExitCode::from(u8::try_from(code.rem_euclid(256)).unwrap_or(1))
}

fn main() -> ExitCode {
    // nosemgrep: rust.lang.security.args-os.args-os -- names a command and its paths, plus absolute UTF-8 argv[0] fallback only if current_exe fails
    let mut iter = std::env::args_os();
    let argv0 = iter.next();
    let raw_args: Vec<OsString> = iter.collect();
    if raw_args.first().is_some_and(|a| a == "hook") {
        return run_hook(argv0, &raw_args[1..]);
    }
    let args: Vec<String> = raw_args
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if args.first().is_some_and(|a| a == "mcp") {
        let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
        return ExitCode::from(mcp::main(
            std::env::current_dir(),
            stdin.lock(),
            stdout.lock(),
            std::io::stderr(),
        ));
    }
    let ctx = Ctx {
        root: root(),
        env: std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect(),
    };
    if let Some(code) = stream(&ctx, &args, &mut std::io::stdout(), &mut std::io::stderr()) {
        return ExitCode::from(code);
    }
    let mut out = run(&ctx, &args);
    let mut code = out.code;
    if let Err(e) = emit(&mut std::io::stdout(), &out.stdout) {
        out.err(format!("puritanical-tools: cannot write output: {e}"));
        code = code.max(1);
    }
    if emit(&mut std::io::stderr(), &out.stderr).is_err() {
        code = code.max(1);
    }
    ExitCode::from(code)
}

/// Writes `text` as Node does, a lone surrogate as U+FFFD. A closed pipe
/// (`| head`) is not an error; any other failure is.
fn emit(w: &mut impl Write, text: &str) -> std::io::Result<()> {
    match w
        .write_all(js::lossy(text).as_bytes())
        .and_then(|()| w.flush())
    {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::emit;
    use std::io::{Error, ErrorKind, Write};

    /// A writer that fails every write with `kind`.
    struct Fails(ErrorKind);

    impl Write for Fails {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(Error::from(self.0))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn only_a_closed_pipe_is_ignored() {
        assert!(emit(&mut Fails(ErrorKind::BrokenPipe), "x").is_ok());
        assert!(emit(&mut Fails(ErrorKind::StorageFull), "x").is_err());
        let mut buf = Vec::new();
        emit(&mut buf, "ok").expect("written");
        assert_eq!(buf, b"ok");
        assert!(Fails(ErrorKind::Other).flush().is_ok());
    }
}
