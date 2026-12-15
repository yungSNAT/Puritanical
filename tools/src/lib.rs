// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Tooling and native hook runtime for Puritanical: hot-path hooks,
//! generated files CI checks, and benchmark runners and analysis.

pub mod ablation;
pub mod agentic;
pub mod aggregate;
pub mod answers;
pub mod bench;
pub mod grade;
pub mod hooks;
pub mod js;
pub mod live;
pub mod mcp;
pub mod normalize_pi;
pub mod pooled;
pub mod prune;
pub mod quality;
pub mod readme_art;
pub mod replay;
pub mod report;
pub mod rules;
pub mod score;
pub mod stats;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "usage: puritanical-tools <command>
  rules [--check]          write (or verify) the per-agent rule copies
  readme-art [--check]     write (or verify) assets/readme/
  aggregate [--json]       billed tokens per arm (RAW_DIR, default benchmarks/results/raw)
  pooled <dir>...          pooled ratios with a bootstrap interval (ARMS)
  answers <run-dir> [arm ...]  write <run-dir>/ANSWERS.md
  normalize-pi <events.jsonl>  Pi's event stream as one benchmark cell
  agentic-score [--json]   agentic suite table (RAW_DIR, ARMS)
  agentic-run [model] [seeds] [parallel]  run the agentic suite (RAW_DIR, ARMS, FIXTURES)
  quality-run [model] [seeds] [parallel]  run the quality suite (RAW_DIR)
  quality-grade [--json]   grade the quality suite (RAW_DIR)
  live [model] [raw-dir]   run the live suite (HARNESS, SUITE, ARMS)
  ablation <out-dir> <seeds> <parallel> <arm>...  named rulesets side by side
  replay [claude|pi] [dir]    savings from replaying your own session transcripts through the compressor
  report [options] [file...]  measured before-and-after report (Markdown; --svg card)
  mcp                      stdio MCP server with read-only tools, rooted at the current directory
  hook <compress-output|run> [args...]  native hot-path hook runtime
  prune [--apply -- <check>]  cut the dead Rust code the compiler finds, keeping each cut only if <check> passes
  prune undo | prune keep  restore the last run's files, or accept its cuts";

/// What a command prints and its exit status.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub stdout: String,
    pub stderr: String,
    pub code: u8,
}

impl Out {
    /// A failure with one line on stderr.
    #[must_use]
    pub fn fail(message: impl Into<String>) -> Self {
        Self {
            stderr: message.into() + "\n",
            code: 1,
            ..Self::default()
        }
    }

    /// `console.log(line)`.
    pub fn say(&mut self, line: impl AsRef<str>) {
        self.stdout.push_str(line.as_ref());
        self.stdout.push('\n');
    }

    /// `console.error(line)`.
    pub fn err(&mut self, line: impl AsRef<str>) {
        self.stderr.push_str(line.as_ref());
        self.stderr.push('\n');
    }
}

/// The repository and the environment a command reads.
pub struct Ctx {
    pub root: PathBuf,
    pub env: HashMap<String, String>,
}

impl Ctx {
    #[must_use]
    pub fn var(&self, key: &str) -> Option<&str> {
        self.env
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// `RAW_DIR` when set, else `default` under the repository.
    #[must_use]
    pub fn raw_dir(&self, default: &str) -> PathBuf {
        self.var("RAW_DIR")
            .map_or_else(|| self.root.join(default), PathBuf::from)
    }
}

/// Writes `text` to `path`, creating its directory. A lone surrogate becomes
/// U+FFFD, as `fs.writeFileSync` writes it.
///
/// # Errors
/// The directory or file cannot be written.
pub fn write(path: &Path, text: &str) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(fail)?;
    std::fs::write(path, js::lossy(text)).map_err(fail)
}

/// Compares or writes one generated file. `stale` is the `--check` failure line.
#[must_use]
pub fn sync_file(path: &Path, want: &str, check: bool, stale: &str) -> Option<Out> {
    if check {
        let have = std::fs::read_to_string(path).unwrap_or_default();
        return (have != want).then(|| Out::fail(stale));
    }
    write(path, want).err().map(Out::fail)
}

/// Runs one command line (without the program name).
#[must_use]
pub fn run(ctx: &Ctx, args: &[String]) -> Out {
    let (cmd, rest) = args
        .split_first()
        .map_or(("", &[][..]), |(c, rest)| (c.as_str(), rest));
    generate(&ctx.root, cmd, rest)
        .or_else(|| analyse(ctx, cmd, rest))
        .or_else(|| (cmd == "prune").then(|| prune::run(ctx, rest)))
        .or_else(|| {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = stream(ctx, args, &mut out, &mut err)?;
            Some(Out {
                stdout: String::from_utf8_lossy(&out).into_owned(),
                stderr: String::from_utf8_lossy(&err).into_owned(),
                code,
            })
        })
        .unwrap_or_else(|| about(cmd))
}

/// The benchmark runners, which print as they go. `None` for any other command.
pub fn stream(
    ctx: &Ctx,
    args: &[String],
    out: &mut (dyn Write + Send),
    err: &mut (dyn Write + Send),
) -> Option<u8> {
    let (cmd, rest) = args.split_first()?;
    let run: fn(&Ctx, &[String], &bench::Console) -> u8 = match cmd.as_str() {
        "agentic-run" => agentic::run,
        "quality-run" => quality::run,
        "live" => live::run,
        "ablation" => ablation::run,
        _ => return None,
    };
    Some(run(ctx, rest, &bench::Console::new(out, err)))
}

fn has(rest: &[String], flag: &str) -> bool {
    rest.iter().any(|a| a == flag)
}

/// The generated-file commands. They write only into a Puritanical clone, so
/// a release binary run outside one (its built-in root is the build
/// machine's checkout) refuses instead of creating that path.
fn generate(root: &Path, cmd: &str, rest: &[String]) -> Option<Out> {
    let run: fn(&Path, bool) -> Out = match cmd {
        "rules" => rules::run,
        "readme-art" => readme_art::run,
        _ => return None,
    };
    if !is_clone(root) {
        return Some(Out::fail(format!(
            "{}: not a Puritanical clone; set PURITANICAL_ROOT to one",
            root.display()
        )));
    }
    Some(run(root, has(rest, "--check")))
}

/// A root whose `package.json` names this package. An unrelated npm project
/// is not a clone.
fn is_clone(root: &Path) -> bool {
    std::fs::read(root.join("package.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|v| v["name"] == "@yungsnat/puritanical")
}

/// The benchmark analysis commands.
fn analyse(ctx: &Ctx, cmd: &str, rest: &[String]) -> Option<Out> {
    Some(match cmd {
        "aggregate" => aggregate::run(ctx, has(rest, "--json")),
        "pooled" => pooled::run(ctx, rest),
        "answers" => answers::run(rest),
        "normalize-pi" => normalize_pi::run(rest),
        "agentic-score" => score::run(ctx, has(rest, "--json")),
        "quality-grade" => grade::run(ctx, has(rest, "--json")),
        "replay" => replay::run(ctx, rest),
        "report" => report::run(rest),
        _ => return None,
    })
}

/// Version, help, or usage for anything else.
fn about(cmd: &str) -> Out {
    match cmd {
        "--version" | "-V" => Out {
            stdout: format!("puritanical-tools {}\n", env!("CARGO_PKG_VERSION")),
            ..Out::default()
        },
        "help" | "--help" | "-h" => Out {
            stdout: format!("{USAGE}\n"),
            ..Out::default()
        },
        _ => Out {
            stderr: format!("{USAGE}\n"),
            code: 2,
            ..Out::default()
        },
    }
}
