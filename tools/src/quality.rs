// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Quality benchmark: does the ruleset change how often the model is right?
//!
//! Two arms, identical prompt, identical model. vanilla appends nothing;
//! chisle appends `skills/puritanical/SKILL.md` (frontmatter stripped) as the
//! system prompt, exactly what the shipped skill does. `quality-grade` grades
//! every cell. Resumable: a cell whose raw JSON already exists is skipped, so
//! point `RAW_DIR` at a fresh directory when the ruleset changes.

use crate::Ctx;
use crate::bench::{self, Console, Limits};
use crate::js;
use serde_json::Value;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// Response-format lines, appended here so both arms get byte-identical prompts.
const MATH_FMT: &str = " End your reply with a final line of exactly: ANSWER: <value>";
const CODE_FMT: &str = " Reply with exactly one JavaScript code block containing the function, and no other code block.";

struct Cell {
    name: String,
    label: String,
    arm: &'static str,
    prompt: String,
}

/// `quality-run [model] [seeds] [parallel]`.
pub fn run(ctx: &Ctx, args: &[String], con: &Console) -> u8 {
    match go(ctx, args, con) {
        Ok(()) => 0,
        Err(e) => {
            con.err(&e);
            1
        }
    }
}

/// Every cell, arm by arm and seed by seed.
fn cells(here: &Path, seeds: f64) -> Result<Vec<Cell>, String> {
    let list = |f: &str| {
        js::read_json(&here.join(f))
            .and_then(|v| v.as_array().cloned())
            .ok_or_else(|| format!("{f}: not a JSON list"))
    };
    let (math, code) = (list("math.json")?, list("code.json")?);
    let mut cells = Vec::new();
    for arm in ["vanilla", "chisle"] {
        for seed in 1..=bench::count(seeds) {
            for (suite, items, fmt) in [("math", &math, MATH_FMT), ("code", &code, CODE_FMT)] {
                for item in items {
                    let id = js::string(item.get("id"));
                    cells.push(Cell {
                        name: format!("{suite}__{id}__{arm}__{seed}.json"),
                        label: format!("{suite}/{id}/{arm}/{seed}"),
                        arm,
                        prompt: js::string(item.get("prompt")) + fmt,
                    });
                }
            }
        }
    }
    Ok(cells)
}

fn go(ctx: &Ctx, args: &[String], con: &Console) -> Result<(), String> {
    let (model, seeds, par) = bench::counts(args, "8");
    let root = bench::root(ctx);
    let raw = bench::resolve(&ctx.raw_dir("benchmarks/quality/raw"));
    std::fs::create_dir_all(&raw).map_err(|e| format!("{}: {e}", raw.display()))?;

    // Isolated config: credentials only, so no personal settings, CLAUDE.md or plugins leak in.
    let iso = bench::temp(ctx, "chisle-bench-")?;
    bench::copy_into(
        &bench::home(ctx).join(".claude").join(".credentials.json"),
        iso.path(),
    )?;
    let prompt_file = iso.path().join("chisle.txt");
    let skill = root.join("skills").join("puritanical").join("SKILL.md");
    crate::write(&prompt_file, &bench::prompt(&skill, "chisle")?)?;
    let cells = cells(&root.join("benchmarks").join("quality"), seeds)?;
    let total = cells.len();
    let todo: VecDeque<Cell> = cells
        .into_iter()
        .filter(|c| !raw.join(&c.name).exists())
        .collect();
    con.say(&format!(
        "model {model} | seeds {} | parallel {} | {} of {total} cells to run",
        js::num(seeds),
        js::num(par),
        todo.len()
    ));
    let run = Run {
        ctx,
        con,
        model,
        raw: &raw,
        prompt_file: &prompt_file,
        cwd: bench::tmpdir(ctx),
        todo: todo.len(),
        done: AtomicUsize::new(0),
        failed: AtomicUsize::new(0),
        limited: AtomicBool::new(false),
    };
    bench::pool(par, todo, &run.limited, |c| run.cell(&c));
    con.say(&format!(
        "done. {} written, {} failed -> {}",
        run.done.load(Ordering::SeqCst),
        run.failed.load(Ordering::SeqCst),
        raw.display()
    ));
    if run.limited.load(Ordering::SeqCst) {
        con.say("STOPPED: usage limit reached. No partial cells were written; re-run to resume.");
    }
    Ok(())
}

struct Run<'a, 'c> {
    ctx: &'a Ctx,
    con: &'a Console<'c>,
    model: &'a str,
    raw: &'a Path,
    prompt_file: &'a Path,
    cwd: PathBuf,
    todo: usize,
    done: AtomicUsize,
    failed: AtomicUsize,
    limited: AtomicBool,
}

/// A usage-limit refusal is not a measurement: it grades as a wrong answer
/// and silently poisons every later cell. No output tokens, or a short,
/// error-shaped result, is one.
fn refused(stdout: &str) -> bool {
    let parsed = js::keep_lone(stdout)
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or_default();
    let result = parsed.get("result");
    let text = if js::truthy(result) {
        js::string(result)
    } else {
        String::new()
    };
    let usage = parsed.get("usage").filter(|u| js::truthy(Some(u)));
    !js::truthy(usage.and_then(|u| u.get("output_tokens"))) || bench::refusal(&text)
}

impl Run<'_, '_> {
    fn cell(&self, c: &Cell) {
        let label = &c.label;
        let mut args: Vec<String> = [
            "-p",
            &c.prompt,
            "--model",
            self.model,
            "--output-format",
            "json",
        ]
        .map(String::from)
        .into();
        if c.arm == "chisle" {
            args.extend([
                "--append-system-prompt-file".into(),
                self.prompt_file.to_string_lossy().into_owned(),
            ]);
        }
        let config = self.prompt_file.parent().expect("in the config dir");
        let mut cmd = bench::command(
            self.ctx,
            "claude",
            &[("HOME", &self.cwd), ("CLAUDE_CONFIG_DIR", config)],
        );
        cmd.args(&args).current_dir(&self.cwd);
        let limits = Limits {
            timeout: Duration::from_secs(180),
            max_buffer: 32 << 20,
            kill: false,
        };
        let r = bench::exec(&mut cmd, b"", limits);
        if r.exec_error("claude", &args).is_some() || r.stdout.is_empty() {
            self.failed.fetch_add(1, Ordering::SeqCst);
            self.con.say(&format!("  fail {label}"));
            return;
        }
        if refused(&r.stdout) {
            self.limited.store(true, Ordering::SeqCst);
            self.con.say(&format!("  {label} LIMITED — not recorded"));
            return;
        }
        if let Err(e) = crate::write(&self.raw.join(&c.name), &r.stdout) {
            self.con.err(&e);
            return;
        }
        let done = self.done.fetch_add(1, Ordering::SeqCst) + 1;
        if done.is_multiple_of(10) {
            self.con.say(&format!("  {done}/{}", self.todo));
        }
    }
}

#[cfg(test)]
#[path = "quality_tests.rs"]
mod tests;
