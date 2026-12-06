// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Side-by-side ruleset benchmark: any number of named rulesets in one run, so
//! an old and a new ruleset (and the rivals) answer the same prompts in the
//! same session of the same model. `live` fixes its arm names; this does not.
//!
//! Same isolation and prompts as `live`: a credentials-only config dir,
//! `--tools ""`, `--strict-mcp-config`, and its default and large suites. Also
//! requests thinking summaries and keeps them beside each cell
//! (`<task>__<arm>.think.txt`), to see what the extra reasoning is about.
//! Resumable: a cell whose JSON exists is skipped.

use crate::bench::{self, Console, Limits};
use crate::live::{TASKS, TASKS_LARGE};
use crate::{Ctx, js};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const USAGE: &str = "usage: puritanical-tools ablation <out-dir> <seeds> <parallel> <arm>...";

/// Stream JSON with thinking summaries, no tools and no account MCP servers.
const FLAGS: [&str; 8] = [
    "--output-format",
    "stream-json",
    "--verbose",
    "--tools",
    "",
    "--strict-mcp-config",
    "--settings",
    r#"{"showThinkingSummaries":true}"#,
];

/// The wait before retry `n` is `n` times this.
const RETRY: Duration = if cfg!(test) {
    Duration::from_millis(1)
} else {
    Duration::from_secs(60)
};

struct Arm {
    name: String,
    prompt: Option<PathBuf>,
}

struct Cell<'a> {
    suite: String,
    dir: PathBuf,
    task: &'a str,
    prompt: &'a str,
    arm: &'a Arm,
}

impl Cell<'_> {
    fn file(&self, ext: &str) -> PathBuf {
        self.dir
            .join(format!("{}__{}.{ext}", self.task, self.arm.name))
    }
}

/// `ablation <out-dir> <seeds> <parallel> <arm>...`, where an arm is
/// `vanilla` or `name=path/to/SKILL.md` (frontmatter is stripped).
pub fn run(ctx: &Ctx, args: &[String], con: &Console) -> u8 {
    match go(ctx, args, con) {
        Ok(()) => 0,
        Err((message, code)) => {
            con.err(&message);
            code
        }
    }
}

/// A valid arm name: `/^[A-Za-z0-9_-][A-Za-z0-9._-]*$/`. Arm names become
/// file names in the private temporary directory and the output directory.
fn valid(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    name.chars().next().is_some_and(ok) && name.chars().all(|c| ok(c) || c == '.')
}

/// An arm from `name` or `name=file`; a file's body becomes its prompt file in `iso`.
fn arm(spec: &str, iso: &Path) -> Result<Arm, String> {
    let mut parts = spec.split('=');
    let name = parts.next().unwrap_or_default().to_owned();
    let Some(file) = parts.next().filter(|f| !f.is_empty()) else {
        return Ok(Arm { name, prompt: None });
    };
    let text = js::read(Path::new(file)).map_err(|e| format!("{file}: {e}"))?;
    let first = text.split('\n').next().unwrap_or_default();
    let body = if bench::has_rule(first) {
        bench::skill_body(&text)
    } else {
        js::trim(&text).to_owned()
    };
    let prompt = iso.join(format!("{name}.txt"));
    crate::write(&prompt, &(body + "\n"))?;
    Ok(Arm {
        name,
        prompt: Some(prompt),
    })
}

/// Every cell: seed by seed, suite by suite, task by task, arm by arm.
fn cells<'a>(out: &str, seeds: &str, arms: &'a [Arm]) -> Vec<Cell<'a>> {
    let mut cells = Vec::new();
    for s in 1..=bench::count(bench::number(seeds)) {
        for (suite, tasks) in [("default", TASKS), ("large", TASKS_LARGE)] {
            for line in tasks.split('\n') {
                let mut fields = line.split('\t');
                let task = fields.next().unwrap_or_default();
                let prompt = fields.nth(1).unwrap_or("undefined");
                for arm in arms {
                    let suite = format!("{suite}-s{s}");
                    let dir = Path::new(out).join(&suite);
                    cells.push(Cell {
                        suite,
                        dir,
                        task,
                        prompt,
                        arm,
                    });
                }
            }
        }
    }
    cells
}

fn go(ctx: &Ctx, args: &[String], con: &Console) -> Result<(), (String, u8)> {
    let out = args.first().filter(|o| !o.is_empty());
    let (Some(out), Some(specs)) = (out, args.get(3..).filter(|s| !s.is_empty())) else {
        return Err((USAGE.into(), 2));
    };
    let (seeds, par) = (&args[1], &args[2]);
    let model = ctx.var("MODEL").unwrap_or("claude-haiku-4-5-20251001");
    check_names(specs)?;
    let fail = |e: String| (e, 1);
    let iso = bench::temp(ctx, "chisle-ablation-").map_err(fail)?;
    let work = bench::temp(ctx, "chisle-ablation-work-").map_err(fail)?;
    let credentials = bench::home(ctx).join(".claude/.credentials.json");
    bench::copy_into(&credentials, iso.path()).map_err(fail)?;
    let arms = specs
        .iter()
        .map(|s| arm(s, iso.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(fail)?;
    let cells = cells(out, seeds, &arms);
    let total = cells.len();
    let todo: VecDeque<Cell> = cells
        .into_iter()
        .filter(|c| !c.file("json").exists())
        .collect();
    con.say(&format!(
        "{model} | {}/{total} cells | parallel {par}",
        todo.len()
    ));
    let run = Run {
        ctx,
        con,
        model,
        iso: iso.path(),
        work: work.path(),
        limited: AtomicBool::new(false),
    };
    bench::pool(bench::number(par), todo, &run.limited, |c| run.cell(&c));
    if run.limited.load(Ordering::SeqCst) {
        con.say("STOPPED after repeated failures (usage limit?). Re-run to resume.");
    } else {
        con.say(&format!("done -> {out}"));
    }
    Ok(())
}

/// Each spec's arm name, before `=`, must be a safe file name part.
fn check_names(specs: &[String]) -> Result<(), (String, u8)> {
    let names = specs
        .iter()
        .map(|s| s.split('=').next().unwrap_or_default());
    if let Some(bad) = names.into_iter().find(|n| !valid(n)) {
        let shown = js::stringify(&Value::String(bad.into()), 0);
        let why = "use letters, digits, '-', '_' and '.', not leading '.'";
        return Err((format!("ablation: invalid arm name {shown}: {why}"), 2));
    }
    Ok(())
}

struct Run<'a, 'c> {
    ctx: &'a Ctx,
    con: &'a Console<'c>,
    model: &'a str,
    iso: &'a Path,
    work: &'a Path,
    limited: AtomicBool,
}

/// The final result event and the thinking summaries from a stream-json transcript.
fn parse_stream(stdout: &str) -> (Option<Value>, Vec<String>) {
    let (mut result, mut thinking) = (None, Vec::new());
    for line in stdout.split('\n') {
        let Some(e) = js::keep_lone(line).and_then(|l| serde_json::from_str::<Value>(&l).ok())
        else {
            continue;
        };
        let kind = e.get("type").and_then(Value::as_str);
        if kind == Some("assistant") {
            let blocks = e
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array);
            for b in blocks.into_iter().flatten() {
                let text = b.get("thinking").filter(|t| js::truthy(Some(t)));
                if let (Some("thinking"), Some(t)) = (b.get("type").and_then(Value::as_str), text) {
                    thinking.push(js::string(Some(t)));
                }
            }
        }
        if kind == Some("result") {
            result = Some(e);
        }
    }
    (result, thinking)
}

/// No result, no output tokens, an error, or a short error-shaped answer: a
/// limit hit, not an answer about rate limiting.
fn unrecorded(result: Option<&Value>, text: &str) -> bool {
    let tokens = result
        .and_then(|r| r.get("usage"))
        .filter(|u| js::truthy(Some(u)))
        .and_then(|u| u.get("output_tokens"));
    !js::truthy(tokens)
        || js::truthy(result.and_then(|r| r.get("is_error")))
        || bench::refusal(text)
}

impl Run<'_, '_> {
    /// Runs a cell until it records, retrying after 1, 2, ... minutes, at most 6 times.
    fn cell(&self, c: &Cell) {
        for tries in 1.. {
            let Some(why) = self.attempt(c) else {
                return;
            };
            self.con.say(&format!(
                "  {}/{}/{} not recorded (try {tries}): {}",
                c.suite,
                c.task,
                c.arm.name,
                js::slice(&why, 120)
            ));
            if tries >= 6 {
                self.limited.store(true, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(RETRY * tries);
        }
    }

    /// One call; `None` once the cell is written, else why it was not.
    fn attempt(&self, c: &Cell) -> Option<String> {
        let _ = std::fs::create_dir_all(&c.dir);
        let mut args: Vec<String> = ["-p", c.prompt, "--model", self.model]
            .map(String::from)
            .into();
        args.extend(FLAGS.map(String::from));
        if let Some(p) = &c.arm.prompt {
            args.extend([
                "--append-system-prompt-file".into(),
                p.to_string_lossy().into_owned(),
            ]);
        }
        let mut cmd = bench::command(
            self.ctx,
            "claude",
            &[("HOME", self.work), ("CLAUDE_CONFIG_DIR", self.iso)],
        );
        cmd.args(&args).current_dir(self.work);
        let limits = Limits {
            timeout: Duration::from_secs(240),
            max_buffer: 64 << 20,
            kill: false,
        };
        let r = bench::exec(&mut cmd, b"", limits);
        let (result, thinking) = parse_stream(&r.stdout);
        let answer = result
            .as_ref()
            .and_then(|r| r.get("result"))
            .filter(|t| js::truthy(Some(t)));
        let text = answer.map_or_default(|t| js::string(Some(t)));
        if unrecorded(result.as_ref(), &text) {
            return Some(if text.is_empty() {
                r.exec_error("claude", &args).unwrap_or_default()
            } else {
                text
            });
        }
        let written = crate::write(
            &c.file("json"),
            &js::stringify(&result.unwrap_or_default(), 0),
        )
        .and_then(|()| crate::write(&c.file("think.txt"), &thinking.join("\n\n---\n\n")));
        if let Err(e) = written {
            self.con.err(&e);
        }
        None
    }
}

#[cfg(test)]
#[path = "ablation_tests.rs"]
mod tests;
