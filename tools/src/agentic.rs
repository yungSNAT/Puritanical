// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Agentic benchmark: the arms get a real repo and real tools, not a chat prompt.
//!
//! Each fixture is a small repo with a planted trap that only a careful agent
//! avoids: an existing helper that should be reused, a shared bug with three
//! call sites, a one-line config ask that invites a framework. The agent never
//! sees the test: `test.js` is copied in after the run and decides pass or fail.
//! Resumable: a cell whose result JSON already exists is skipped.

use crate::Ctx;
use crate::bench::{self, Console, Limits};
use crate::js::{self, json_num, stringify};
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
    crate::write(
        &iso.path().join("chisle.txt"),
        &bench::prompt(&skill, "chisle")?,
    )?;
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

/// One file's non-blank line count and its text, which stands for its hash.
struct Stat {
    loc: usize,
    text: String,
}

/// Every file under `dir` but `node_modules` and `.git`, depth first.
fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
    for name in js::read_dir(dir).unwrap_or_default() {
        if name == "node_modules" || name == ".git" {
            continue;
        }
        let p = dir.join(&name);
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
            walk(&p, base, out);
        } else {
            out.push(
                p.strip_prefix(base)
                    .unwrap_or(&p)
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
}

/// Each file with its stats. The contents are compared, not line counts: a
/// one-character fix changes no line count.
fn snapshot(root: &Path) -> Vec<(String, Stat)> {
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files
        .into_iter()
        .map(|f| {
            let text = std::fs::read(root.join(&f))
                .map_or_default(|b| String::from_utf8_lossy(&b).into_owned());
            let loc = text.split('\n').filter(|l| !js::trim(l).is_empty()).count();
            (f, Stat { loc, text })
        })
        .collect()
}

/// A truthy field.
fn field<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.get(k).filter(|v| js::truthy(Some(v)))
}

/// One short line per tool call: enough to see the pattern, small enough to commit.
fn summarize(i: &Value) -> String {
    let file = field(i, "file_path").map(|f| {
        let name = bench::basename(&js::string(Some(f))).to_owned();
        let (offset, limit) = (field(i, "offset"), field(i, "limit"));
        if offset.is_none() && limit.is_none() {
            return name;
        }
        let off = offset.map_or_else(|| "1".into(), |o| js::string(Some(o)));
        format!(
            "{name} [{off}+{}]",
            limit.map_or_default(|l| js::string(Some(l)))
        )
    });
    let text = field(i, "command")
        .or_else(|| field(i, "pattern"))
        .map(|v| js::string(Some(v)))
        .or_else(|| file.filter(|f| !f.is_empty()))
        .or_else(|| field(i, "path").map(|v| js::string(Some(v))))
        .unwrap_or_default();
    js::slice(&text, 100)
}

/// Pairs each `tool_result` block with the `tool_use` call before it.
fn record_block(calls: &mut Vec<Map<String, Value>>, b: &Value) {
    let kind = b.get("type").and_then(Value::as_str);
    if kind == Some("tool_use") {
        let mut call = Map::new();
        if let Some(name) = b.get("name") {
            call.insert("tool".into(), name.clone());
        }
        call.insert(
            "input".into(),
            summarize(field(b, "input").unwrap_or(&json!({}))).into(),
        );
        calls.push(call);
    }
    if kind == Some("tool_result") {
        let text = match b.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .map(|x| field(x, "text").map_or_default(|t| js::string(Some(t))))
                .collect(),
            _ => String::new(),
        };
        if let Some(call) = calls.last_mut().filter(|c| !c.contains_key("chars")) {
            call.insert("chars".into(), js::len(&text).into());
            if js::truthy(b.get("is_error")) {
                call.insert("error".into(), true.into());
            }
        }
    }
}

/// The context a request read: its input, cache-creation and cache-read tokens, each `|| 0`.
fn context(u: &Value) -> Value {
    let keys = [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
    ];
    json_num(keys.iter().map(|k| js::number_or_zero(u.get(*k))).sum())
}

/// The result event, the tool calls and each API request's prompt size from a
/// stream-json transcript.
type Prompts = Vec<(Option<Value>, Value)>;

fn parse_stream(stdout: &str) -> (Value, Vec<Map<String, Value>>, Prompts) {
    let mut d = json!({});
    let mut calls = Vec::new();
    let mut prompts: Prompts = Vec::new();
    for line in stdout.split('\n') {
        let Some(e) = js::keep_lone(line).and_then(|l| serde_json::from_str::<Value>(&l).ok())
        else {
            continue;
        };
        if e.get("type").and_then(Value::as_str) == Some("result") {
            d = e.clone();
        }
        let msg = field(&e, "message");
        let usage = msg.and_then(|m| field(m, "usage"));
        if let (Some("assistant"), Some(u)) = (e.get("type").and_then(Value::as_str), usage) {
            let id = msg.and_then(|m| m.get("id")).cloned();
            // A Map keeps the first insertion's place; objects never compare equal.
            let fresh =
                |k: &Option<Value>| k.as_ref().is_some_and(|k| k.is_object() || k.is_array());
            if let Some(slot) = prompts.iter_mut().find(|(k, _)| *k == id && !fresh(k)) {
                slot.1 = context(u);
            } else {
                prompts.push((id, context(u)));
            }
        }
        for b in msg
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            record_block(&mut calls, b);
        }
    }
    (d, calls, prompts)
}

/// A truthy field, or 0.
fn or_zero(v: &Value, k: &str) -> Value {
    field(v, k).cloned().unwrap_or_else(|| 0.into())
}

fn record_run(rec: &mut Map<String, Value>, stdout: &str) {
    let (d, calls, prompts) = parse_stream(stdout);
    if let Some(u) = field(&d, "usage") {
        if let Some(out) = u.get("output_tokens") {
            rec.insert("out_tokens".into(), out.clone());
        }
        rec.insert("input_tokens".into(), context(u));
    } else {
        rec.insert("out_tokens".into(), 0.into());
        rec.insert("input_tokens".into(), 0.into());
    }
    rec.insert("cost_usd".into(), or_zero(&d, "total_cost_usd"));
    rec.insert("turns".into(), or_zero(&d, "num_turns"));
    let answer = field(&d, "result").map_or_default(|r| js::string(Some(r)));
    rec.insert("answer".into(), js::trim(&answer).into());
    rec.insert(
        "tool_calls".into(),
        calls.into_iter().map(Value::Object).collect(),
    );
    rec.insert(
        "request_prompts".into(),
        prompts.into_iter().map(|(_, v)| v).collect(),
    );
}

fn record_compression(rec: &mut Map<String, Value>, cfg: &Path) {
    let stats = js::read_json(&cfg.join(".puritanical-compress-stats.json")).unwrap_or_default();
    rec.insert("compressed_chars".into(), or_zero(&stats, "savedChars"));
    rec.insert("compress_events".into(), or_zero(&stats, "events"));
}

/// A usage-limit refusal is not a measurement. Writing it would score as "the
/// agent changed nothing", which is how a limit hit mid-suite once produced
/// 89 fake failures.
fn limit_hit(rec: &Map<String, Value>) -> bool {
    !js::truthy(rec.get("out_tokens"))
        || bench::refusal(
            rec.get("answer")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
}

fn record_changes(rec: &mut Map<String, Value>, repo: &Path, before: &[(String, Stat)]) {
    let after = snapshot(repo);
    let find = |f: &str| before.iter().find(|(b, _)| b == f).map(|(_, s)| s);
    let created: Vec<&str> = after
        .iter()
        .filter(|(f, _)| find(f).is_none())
        .map(|(f, _)| f.as_str())
        .collect();
    let touched: Vec<&str> = after
        .iter()
        .filter(|(f, s)| find(f).is_some_and(|b| b.text != s.text))
        .map(|(f, _)| f.as_str())
        .collect();
    let loc = |v: &[(String, Stat)]| v.iter().map(|(_, s)| s.loc).sum::<usize>();
    let (lb, la) = (loc(before), loc(&after));
    rec.insert("files_created".into(), created.into());
    rec.insert("files_touched".into(), touched.into());
    rec.insert("loc_before".into(), lb.into());
    rec.insert("loc_after".into(), la.into());
    rec.insert("loc_delta".into(), json_num(la as f64 - lb as f64));
    let pkg = js::read_json(&repo.join("package.json")).unwrap_or_default();
    let mut deps: Vec<String> = Vec::new();
    for k in ["dependencies", "devDependencies"] {
        for name in pkg
            .get(k)
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(Map::keys)
        {
            if !deps.contains(name) {
                deps.push(name.clone());
            }
        }
    }
    rec.insert("deps_added".into(), deps.into());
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
            "chisle-hook" | "rtk-chisle-hook" => {
                // Own config dir per cell: the hook keeps its on/off flag, savings
                // ledger and spill files there, and parallel cells must not share them.
                let cfg = work.join("cfg");
                std::fs::create_dir(&cfg)?;
                std::fs::copy(
                    self.iso.join(".credentials.json"),
                    cfg.join(".credentials.json"),
                )?;
                std::fs::write(cfg.join(".puritanical-active"), "on")?;
                (
                    Some(if arm == "rtk-chisle-hook" {
                        &s.rtk_hook
                    } else {
                        &s.hook
                    }),
                    cfg,
                )
            }
            _ => (None, self.iso.clone()),
        };
        if let Some(s) = settings {
            args.extend(["--settings".into(), s.clone()]);
        }
        Ok((args, cfg))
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
