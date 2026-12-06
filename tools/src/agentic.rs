// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Agentic benchmark: the arms get a real repo and real tools, not a chat prompt.
//!
//! Each fixture is a small repo with a planted trap that only a careful agent
//! avoids: an existing helper that should be reused, a shared bug with three
//! call sites, a one-line config ask that invites a framework. The agent never
//! sees the test: `test.js` is copied in after the run and decides pass or fail.
//! Resumable: a cell whose result JSON already exists is skipped.

mod record;

use crate::Ctx;
use crate::bench::{self, Console, Limits};
use crate::js::{self, stringify};
use record::{limit_hit, record_changes, record_compression, record_run, snapshot};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tempfile::TempDir;

const KNOWN_ARMS: [&str; 7] = [
    "vanilla",
    "chisle",
    "chisle-hook",
    "chisle-trim",
    "ponytail",
    "rtk",
    "rtk-chisle-hook",
];

/// `agentic-run [model] [seeds] [parallel]`.
pub fn run(ctx: &Ctx, args: &[String], con: &Console) -> u8 {
    match go(ctx, args, con) {
        Ok(()) => 0,
        Err(e) => {
            con.err(&e);
            1
        }
    }
}

/// Everything a cell needs that is fixed for the run.
struct Setup<'a, 'c> {
    ctx: &'a Ctx,
    con: &'a Console<'c>,
    model: &'a str,
    fix: PathBuf,
    iso: PathBuf,
    settings: Settings,
    limited: AtomicBool,
}

/// The `--settings` value for each arm that takes one.
struct Settings {
    trim: String,
    hook: String,
    rtk: String,
    rtk_hook: String,
}

/// The chisle-hook arm: the ruleset plus the shipped `PreToolUse` wrapper and
/// `PostToolUse` compressor, taken verbatim from `plugin.json` so the arm cannot
/// drift from what users install. The RTK arms add the hook `rtk init -g`
/// installs, so they match a real RTK user.
fn settings(ctx: &Ctx, root: &Path) -> Result<Settings, String> {
    let file = root.join(".claude-plugin").join("plugin.json");
    let plugin =
        js::read_json(&file).ok_or_else(|| format!("{}: not readable JSON", file.display()))?;
    let (pre, post) = (
        &plugin["hooks"]["PreToolUse"],
        &plugin["hooks"]["PostToolUse"],
    );
    let plugin_root =
        |v: Value| stringify(&v, 0).replace("${CLAUDE_PLUGIN_ROOT}", &root.to_string_lossy());
    let deny: Vec<&str> = ctx
        .var("TRIM_TOOLS")
        .unwrap_or("Workflow,ScheduleWakeup,ReportFindings,ShareOnboardingGuide,SendFeedback")
        .split(',')
        .collect();
    let rtk = json!([{ "matcher": "Bash", "hooks": [{ "type": "command", "command": "rtk hook claude" }] }]);
    let mut rtk_pre = rtk.as_array().cloned().unwrap_or_default();
    rtk_pre.extend(pre.as_array().cloned().unwrap_or_default());
    Ok(Settings {
        trim: stringify(&json!({ "permissions": { "deny": deny } }), 0),
        hook: plugin_root(json!({ "hooks": { "PreToolUse": pre, "PostToolUse": post } })),
        rtk: stringify(&json!({ "hooks": { "PreToolUse": rtk } }), 0),
        rtk_hook: plugin_root(json!({ "hooks": { "PreToolUse": rtk_pre, "PostToolUse": post } })),
    })
}

/// The ponytail arm: the rival's skill body, appended the same way.
fn ponytail(ctx: &Ctx, iso: &Path, con: &Console) -> Result<(), String> {
    let cache = bench::home(ctx).join(".claude/plugins/cache/ponytail/ponytail");
    let src = ctx.var("PONYTAIL_SKILL").map(PathBuf::from).or_else(|| {
        js::read_dir(&cache)
            .ok()?
            .into_iter()
            .map(|v| {
                cache
                    .join(v)
                    .join("skills")
                    .join("ponytail")
                    .join("SKILL.md")
            })
            .find(|f| f.exists())
    });
    let src = src.ok_or("ponytail SKILL.md not found; set PONYTAIL_SKILL")?;
    crate::write(&iso.join("ponytail.txt"), &bench::prompt(&src, "ponytail")?)?;
    con.say(&format!("ponytail skill: {}", src.display()));
    Ok(())
}

/// The fixtures with a task, or only those `FIXTURES` names.
fn fixtures(ctx: &Ctx, fix: &Path) -> Result<Vec<String>, String> {
    let only: Option<Vec<&str>> = ctx
        .var("FIXTURES")
        .map(|f| f.split(',').map(js::trim).collect());
    let fixtures: Vec<String> = js::read_dir(fix)
        .map_err(|e| format!("{}: {e}", fix.display()))?
        .into_iter()
        .filter(|f| {
            fix.join(f).join("task.txt").exists()
                && only.as_ref().is_none_or(|o| o.contains(&f.as_str()))
        })
        .collect();
    if only.is_some_and(|o| o.len() != fixtures.len()) {
        return Err(format!(
            "unknown fixture in FIXTURES={}",
            ctx.var("FIXTURES").unwrap_or_default()
        ));
    }
    Ok(fixtures)
}

/// The arms `ARMS` names, all of them known.
fn arms(ctx: &Ctx) -> Result<Vec<&str>, String> {
    let arms: Vec<&str> = ctx
        .var("ARMS")
        .unwrap_or("vanilla,chisle")
        .split(',')
        .map(js::trim)
        .filter(|a| !a.is_empty())
        .collect();
    let unknown: Vec<&str> = arms
        .iter()
        .copied()
        .filter(|a| !KNOWN_ARMS.contains(a))
        .collect();
    if !unknown.is_empty() {
        return Err(format!(
            "unknown arm(s): {}; known: {}",
            unknown.join(", "),
            KNOWN_ARMS.join(", ")
        ));
    }
    Ok(arms)
}

/// The private config dir: credentials and the arms' system prompts.
fn isolate(ctx: &Ctx, root: &Path, arms: &[&str], con: &Console) -> Result<TempDir, String> {
    let iso = bench::temp(ctx, "chisle-agentic-")?;
    bench::copy_into(
        &bench::home(ctx).join(".claude").join(".credentials.json"),
        iso.path(),
    )?;
    let skill = ctx
        .var("CHISLE_SKILL")
        .map_or_else(|| root.join("skills/puritanical/SKILL.md"), PathBuf::from);
    let prompt = bench::prompt(&skill, "chisle")?;
    crate::write(&iso.path().join("chisle.txt"), &prompt)?;
    if arms.contains(&"ponytail") {
        ponytail(ctx, iso.path(), con)?;
    }
    Ok(iso)
}

/// The installed rtk's version, which the RTK arms need.
fn rtk(ctx: &Ctx, con: &Console) -> Result<(), String> {
    let limits = Limits {
        timeout: Duration::from_hours(8760),
        max_buffer: 1 << 20,
        kill: false,
    };
    let r = bench::exec(
        bench::command(ctx, "rtk", &[]).arg("--version"),
        b"",
        limits,
    );
    if !r.ok() {
        return Err("rtk arms need rtk on PATH".into());
    }
    con.say(&format!("rtk: {}", js::trim(&r.stdout)));
    Ok(())
}

fn go(ctx: &Ctx, args: &[String], con: &Console) -> Result<(), String> {
    let (model, seeds, par) = bench::counts(args, "5");
    let arms = arms(ctx)?;
    let root = bench::root(ctx);
    let raw = bench::resolve(&ctx.raw_dir("benchmarks/agentic/raw"));
    std::fs::create_dir_all(&raw).map_err(|e| format!("{}: {e}", raw.display()))?;
    let iso = isolate(ctx, &root, &arms, con)?;
    let settings = settings(ctx, &root)?;
    if arms.iter().any(|a| a.starts_with("rtk")) {
        rtk(ctx, con)?;
    }
    let fix = root.join("benchmarks").join("agentic").join("fixtures");
    let fixtures = fixtures(ctx, &fix)?;
    let mut cells = Vec::new();
    for arm in &arms {
        for seed in 1..=bench::count(seeds) {
            for fx in &fixtures {
                let out = raw.join(format!("{fx}__{arm}__{seed}.json"));
                cells.push((fx.as_str(), *arm, seed, out));
            }
        }
    }
    let total = cells.len();
    let todo: VecDeque<_> = cells.into_iter().filter(|c| !c.3.exists()).collect();
    con.say(&format!(
        "model {model} | seeds {} | parallel {} | {} of {total} cells to run",
        js::num(seeds),
        js::num(par),
        todo.len()
    ));
    let setup = Setup {
        ctx,
        con,
        model,
        fix,
        iso: iso.path().to_path_buf(),
        settings,
        limited: AtomicBool::new(false),
    };
    bench::pool(par, todo, &setup.limited, |(fx, arm, seed, out)| {
        setup.cell(fx, arm, seed, &out);
    });
    if setup.limited.load(Ordering::SeqCst) {
        con.say("\nSTOPPED: usage limit reached. No partial cells were written; re-run to resume.");
    }
    con.say(&format!("done -> {}", raw.display()));
    Ok(())
}

impl Setup<'_, '_> {
    /// The hidden test lands only now, after the agent is finished.
    fn hidden_test(&self, fx: &str, repo: &Path, rec: &mut Map<String, Value>) {
        let hidden = repo.join("__hidden_test.js");
        let copied = std::fs::copy(self.fix.join(fx).join("test.js"), &hidden);
        let limits = Limits {
            timeout: Duration::from_secs(20),
            max_buffer: 1 << 20,
            kill: false,
        };
        let mut cmd = bench::command(self.ctx, "node", &[]);
        let r = bench::exec(cmd.arg("__hidden_test.js").current_dir(repo), b"", limits);
        let pass = copied.is_ok() && r.ok();
        let output = if pass {
            String::new()
        } else {
            js::slice(js::trim(&(r.stdout + &r.stderr)), 400)
        };
        rec.insert("pass".into(), pass.into());
        rec.insert("test_output".into(), output.into());
        let _ = std::fs::remove_file(&hidden);
    }

    /// The claude arguments for an arm, with its private config dir for a hook arm.
    fn args(&self, arm: &str, task: &str, work: &Path) -> std::io::Result<(Vec<String>, PathBuf)> {
        // stream-json, so each cell also records the tool calls it made, not only totals.
        let mut args: Vec<String> = [
            "-p",
            js::trim(task),
            "--model",
            self.model,
            "--output-format",
            "stream-json",
            "--verbose",
            "--dangerously-skip-permissions",
        ]
        .map(String::from)
        .into();
        if arm != "vanilla" && arm != "rtk" {
            let prompt = self.iso.join(if arm == "ponytail" {
                "ponytail.txt"
            } else {
                "chisle.txt"
            });
            args.extend([
                "--append-system-prompt-file".into(),
                prompt.to_string_lossy().into_owned(),
            ]);
        }
        let s = &self.settings;
        let (settings, cfg) = match arm {
            "chisle-trim" => (Some(&s.trim), self.iso.clone()),
            "rtk" => (Some(&s.rtk), self.iso.clone()),
            "chisle-hook" | "rtk-chisle-hook" => (
                Some(if arm == "rtk-chisle-hook" {
                    &s.rtk_hook
                } else {
                    &s.hook
                }),
                self.hook_config(work)?,
            ),
            _ => (None, self.iso.clone()),
        };
        if let Some(s) = settings {
            args.extend(["--settings".into(), s.clone()]);
        }
        Ok((args, cfg))
    }

    /// Own config dir per cell: the hook keeps its on/off flag, savings
    /// ledger and spill files there, and parallel cells must not share them.
    fn hook_config(&self, work: &Path) -> std::io::Result<PathBuf> {
        let cfg = work.join("cfg");
        std::fs::create_dir(&cfg)?;
        std::fs::copy(
            self.iso.join(".credentials.json"),
            cfg.join(".credentials.json"),
        )?;
        std::fs::write(cfg.join(".puritanical-active"), "on")?;
        Ok(cfg)
    }

    /// The agent's run in `repo`, with HOME at `work` and its config at `cfg`.
    fn agent(&self, args: &[String], cfg: &Path, work: &Path, repo: &Path) -> bench::Done {
        let mut cmd = bench::command(
            self.ctx,
            "claude",
            &[("HOME", work), ("CLAUDE_CONFIG_DIR", cfg)],
        );
        let limits = Limits {
            timeout: Duration::from_secs(300),
            max_buffer: 32 << 20,
            kill: false,
        };
        bench::exec(cmd.args(args).current_dir(repo), b"", limits)
    }

    fn cell(&self, fx: &str, arm: &str, seed: usize, out: &Path) {
        let label = format!("{fx}/{arm}/{seed}");
        let fail = |e: &dyn std::fmt::Display| self.con.err(&format!("  {label}: {e}"));
        let work = match bench::temp(self.ctx, &format!("wk-{fx}-")) {
            Ok(work) => work,
            Err(e) => return fail(&e),
        };
        let repo = work.path().join("repo");
        if let Err(e) = bench::copy_dir(&self.fix.join(fx).join("repo"), &repo) {
            return fail(&e);
        }
        let before = snapshot(&repo);
        let task = js::read(&self.fix.join(fx).join("task.txt")).unwrap_or_default();
        let (args, cfg) = match self.args(arm, &task, work.path()) {
            Ok(a) => a,
            Err(e) => return fail(&e),
        };
        let r = self.agent(&args, &cfg, work.path(), &repo);
        let mut rec = Map::new();
        rec.insert("fixture".into(), fx.into());
        rec.insert("arm".into(), arm.into());
        rec.insert("seed".into(), seed.into());
        if let Some(error) = r
            .exec_error("claude", &args)
            .filter(|_| r.stdout.is_empty())
        {
            rec.insert("error".into(), js::slice(&error, 200).into());
        } else {
            record_run(&mut rec, &r.stdout);
            if cfg != self.iso {
                record_compression(&mut rec, &cfg);
            }
            if limit_hit(&rec) {
                self.con.say(&format!("  {label} LIMITED — not recorded"));
                self.limited.store(true, Ordering::SeqCst);
                return;
            }
            self.hidden_test(fx, &repo, &mut rec);
            record_changes(&mut rec, &repo, &before);
        }
        let verdict = match (rec.contains_key("error"), rec.get("pass")) {
            (true, _) => "ERROR",
            (false, Some(Value::Bool(true))) => "PASS",
            _ => "FAIL",
        };
        if let Err(e) = crate::write(out, &stringify(&Value::Object(rec), 1)) {
            self.con.err(&e);
        }
        self.con.say(&format!("  {label} {verdict}"));
    }
}

#[cfg(test)]
#[path = "agentic_tests.rs"]
mod tests;
