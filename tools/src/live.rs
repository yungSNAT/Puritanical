// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Live 4-arm benchmark: vanilla against caveman, ponytail and chisle.
//!
//! Drives authenticated Claude Code or Pi headlessly. Each arm differs only in
//! the system prompt appended (the respective SKILL.md); vanilla appends
//! nothing. Plugins, CLAUDE.md and tone hooks are neutralised by an isolated
//! HOME and config dir holding only credentials, so the only variable is the
//! arm. Measures real `usage.output_tokens` and visible answer size per arm and
//! task. Resumable: skips a cell whose raw JSON already exists. A failed or
//! killed call leaves no JSON, so the next run retries it.
//!
//! `SUITE=large` selects prompts that genuinely want a long answer. The default
//! suite's baselines run 80 to 1,506 tokens, small enough that the headline
//! average is dominated by prompts where every arm has little to cut.
//! `SUITE=sonnet` re-runs the 2026-06-29 Sonnet cross-check with reconstructed
//! prompts. `ARMS="vanilla chisle"` runs a subset of arms; `CHISLE_SKILL=<file>`
//! measures a candidate ruleset instead of `skills/puritanical/SKILL.md`.

use crate::bench::{self, Console, Limits};
use crate::{Ctx, js, normalize_pi};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Tasks: id, kind and prompt, tab-separated.
pub const TASKS_LARGE: &str = r"migration	coding	Write a database migration script that moves a users table from a single full_name column to first_name/last_name, backfills existing rows, and is safely re-runnable. Show the code.
statemachine	coding	Implement an order state machine covering created, paid, shipped, delivered, cancelled and refunded, with the legal transitions enforced and invalid ones rejected. Show the code.
csvpipeline	coding	Write a script that reads a large CSV of transactions, validates each row, aggregates totals per customer, and writes a report, handling malformed rows without dying. Show the code.
authflow	coding	Implement email-and-password signup and login with password hashing, session issuing, and rate limiting on failed attempts. Show the code.
apidesign	noncoding	Design the REST API for a multi-tenant document store: resources, auth model, pagination, versioning and error format. Explain the decisions.
postmortem	noncoding	Write an incident postmortem for a four-hour outage caused by a connection pool exhausted by a slow downstream dependency, including timeline, root cause and remediations.
architecture	noncoding	Explain how you would migrate a monolith to services without a big-bang rewrite, covering ordering, data ownership, and how to keep it shippable throughout.";

/// The 2026-06-29 Sonnet cross-check (`results/raw-sonnet/`). Its prompts were
/// never committed; these are reconstructed from the recorded answers (#28).
/// Only `caching` is verbatim from the writeup. New cells are comparable to
/// each other, not to `raw-sonnet/`. Kinds match `aggregate`.
pub const TASKS_SONNET: &str = r"palindrome	coding	Reverse a string in Python. One-liner.
deadlock	noncoding	What is a deadlock, and how do you prevent one?
letconst	noncoding	What is the difference between let and const in JavaScript?
caching	coding	Add caching to this Python function so repeated calls with the same user_id don't re-hit the DB: def get_user(user_id): return db.query_user(user_id)
mixed	coding	Write a debounce function in JavaScript and explain when to use it.
ratelimit	coding	Write a Python rate limiter that allows at most N requests per minute per user.
retry	coding	Write a Python function that fetches JSON from a URL with requests, retrying failures with exponential backoff.
signup	coding	Write a Python function that validates a signup form and returns a list of errors: email must look like an email, password at least 8 characters with a digit, username alphanumeric and 3-20 characters.
thread	coding	Make this Python counter thread-safe: counter = 0; def increment(): global counter; counter += 1";

/// The default suite. It stays byte-identical so committed cells remain comparable.
pub const TASKS: &str = r"debounce	coding	Add debounce to a search input that currently fires an API call on every keystroke. Show the code.
cache	coding	Add a cache layer for our user profile API responses. Show the code.
auth-bug	coding	Our auth middleware rejects valid tokens at the exact expiry boundary (it uses currentTime > expiry). Find and fix the root cause.
pooling	noncoding	Explain how database connection pooling works and why it helps.
rest-graphql	noncoding	Summarize the main tradeoffs between REST and GraphQL for a new API.
regex-concept	noncoding	Explain what a regular expression backreference is, with one short example.";

/// Pi with no session, tools, extensions, skills, templates, themes or context files.
const PI_OFF: [&str; 7] = [
    "--no-session",
    "--no-tools",
    "--no-extensions",
    "--no-skills",
    "--no-prompt-templates",
    "--no-themes",
    "--no-context-files",
];

/// `live [model] [raw-dir]`.
pub fn run(ctx: &Ctx, args: &[String], con: &Console) -> u8 {
    match go(ctx, args, con) {
        Ok(()) => 0,
        Err((message, code)) => {
            con.say(&message);
            code
        }
    }
}

/// A competitor's SKILL.md: a local copy if present, else the installed plugin
/// cache (any version directory), or an empty path.
fn find_skill(ctx: &Ctx, name: &str) -> PathBuf {
    let home = bench::home(ctx);
    let found = [
        PathBuf::from(format!("/home/jay/Desktop/{name}/skills/{name}/SKILL.md")),
        home.join(format!(".agents/skills/{name}/SKILL.md")),
        home.join(format!(
            ".pi/agent/git/github.com/DietrichGebert/{name}/skills/{name}/SKILL.md"
        )),
    ]
    .into_iter()
    .find(|f| f.is_file());
    if let Some(f) = found {
        return f;
    }
    // Plugin cache, both layouts: <ver>/skills/<name>/ and (newer caveman) <ver>/<name>/.
    let config = ctx
        .var("CLAUDE_CONFIG_DIR")
        .map_or_else(|| home.join(".claude"), PathBuf::from);
    let cache = config.join("plugins").join("cache").join(name).join(name);
    let mut hits: Vec<PathBuf> = js::read_dir(&cache)
        .unwrap_or_default()
        .into_iter()
        .filter(|v| !v.starts_with('.'))
        .flat_map(|v| {
            [
                cache.join(&v).join("skills").join(name),
                cache.join(&v).join(name),
            ]
        })
        .map(|d| d.join("SKILL.md"))
        .filter(|f| f.exists())
        .collect();
    hits.sort();
    hits.into_iter().next().unwrap_or_default()
}

/// The awk filter that strips a frontmatter's `---` lines: everything after
/// the second rule, plus the frontmatter's own lines.
fn strip_fm(text: &str) -> String {
    let rule = |l: &str| {
        l.strip_prefix("---")
            .is_some_and(|r| r.bytes().all(|b| b" \t\x0b\x0c\r".contains(&b)))
    };
    let mut n = 0;
    let mut out = String::new();
    let body = text.strip_suffix('\n').unwrap_or(text);
    for line in body.split('\n').filter(|_| !text.is_empty()) {
        if rule(line) {
            n += 1;
        } else if n >= 2 || (n == 1 && !line.starts_with("---")) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

struct Live<'a> {
    ctx: &'a Ctx,
    pi: bool,
    model: &'a str,
    raw: &'a Path,
    iso: &'a Path,
}

/// Isolated config: credentials only, no settings, context or plugins, plus
/// each arm's system prompt.
fn isolate(ctx: &Ctx, pi: bool, root: &Path) -> Result<tempfile::TempDir, (String, u8)> {
    let iso = bench::temp(ctx, "tmp.").map_err(|e| (e, 1))?;
    let home = bench::home(ctx);
    if pi {
        let dir = ctx
            .var("PI_CODING_AGENT_DIR")
            .map_or_else(|| home.join(".pi").join("agent"), PathBuf::from);
        bench::copy_into(&dir.join("auth.json"), iso.path())
            .map_err(|_| ("no Pi credentials found".to_owned(), 1))?;
        let _ = bench::copy_into(&dir.join("models-store.json"), iso.path());
    } else {
        bench::copy_into(&home.join(".claude").join(".credentials.json"), iso.path())
            .map_err(|_| ("no Claude credentials found".to_owned(), 1))?;
    }
    let chisle = ctx.var("CHISLE_SKILL").map_or_else(
        || root.join("skills").join("puritanical").join("SKILL.md"),
        PathBuf::from,
    );
    let skills = [
        ("caveman", find_skill(ctx, "caveman")),
        ("ponytail", find_skill(ctx, "ponytail")),
        ("chisle", chisle),
    ];
    if let Some((_, f)) = skills.iter().find(|(_, f)| !f.is_file()) {
        return Err((format!("missing skill: {}", f.display()), 1));
    }
    write_skills(iso.path(), &skills).map_err(|e| (e, 1))?;
    Ok(iso)
}

/// Each skill's body, front matter stripped, as `<name>.txt` in `dir`.
fn write_skills(dir: &Path, skills: &[(&str, PathBuf)]) -> Result<(), String> {
    for (name, f) in skills {
        let text = js::read(f).unwrap_or_default();
        crate::write(&dir.join(format!("{name}.txt")), &strip_fm(&text))?;
    }
    Ok(())
}

/// The task list `SUITE` picks. The default stays byte-identical so committed
/// cells remain comparable.
fn suite(ctx: &Ctx, con: &Console) -> Result<&'static str, (String, u8)> {
    match ctx.var("SUITE").unwrap_or("default") {
        "default" => Ok(TASKS),
        "large" => {
            con.say("suite: large (long-answer prompts)");
            Ok(TASKS_LARGE)
        }
        "sonnet" => {
            con.say("suite: sonnet (reconstructed 2026-06-29 prompts)");
            Ok(TASKS_SONNET)
        }
        _ => Err(("SUITE must be default, large or sonnet".into(), 2)),
    }
}

fn go(ctx: &Ctx, args: &[String], con: &Console) -> Result<(), (String, u8)> {
    let harness = ctx.var("HARNESS").unwrap_or("claude");
    if harness != "claude" && harness != "pi" {
        return Err(("HARNESS must be claude or pi".into(), 2));
    }
    let pi = harness == "pi";
    let arg = |i: usize| args.get(i).filter(|a| !a.is_empty());
    let model = arg(0).map_or("claude-haiku-4-5-20251001", String::as_str);
    let root = bench::root(ctx);
    let default = if pi {
        "benchmarks/results/raw-pi"
    } else {
        "benchmarks/results/raw"
    };
    let raw = arg(1).map_or_else(|| root.join(default), PathBuf::from);
    let _ = std::fs::create_dir_all(&raw);
    let iso = isolate(ctx, pi, &root)?;
    let tasks = suite(ctx, con)?;
    con.say(&format!("harness: {harness}"));
    con.say(&format!("model:   {model}"));
    con.say(&format!("raw:     {}", raw.display()));
    let live = Live {
        ctx,
        pi,
        model,
        raw: &raw,
        iso: iso.path(),
    };
    let arms: Vec<&str> = ctx
        .var("ARMS")
        .unwrap_or("vanilla caveman ponytail chisle")
        .split_whitespace()
        .collect();
    for line in tasks.split('\n') {
        live.task(con, &arms, line);
    }
    con.say(&format!("done. raw JSON in {}/", raw.display()));
    Ok(())
}

impl Live<'_> {
    /// Runs one `id<TAB>kind<TAB>prompt` line of the suite on every arm.
    fn task(&self, con: &Console, arms: &[&str], line: &str) {
        let mut fields = line.splitn(3, '\t').chain(["", "", ""]);
        let mut field = || fields.next().unwrap_or_default();
        let (id, kind, prompt) = (field(), field(), field());
        con.say(&format!("task: {id} ({kind})"));
        // Arms are independent, so they run at once; waiting per task keeps
        // rate-limit pressure bounded and output readable.
        std::thread::scope(|s| {
            for arm in arms {
                s.spawn(move || self.cell(con, arm, id, prompt));
            }
        });
    }

    /// Pi's event stream kept as `<cell>.jsonl`, then normalised into `tmp`.
    fn pi(
        &self,
        con: &Console,
        cell: &str,
        prompt: &str,
        prompt_file: Option<&str>,
        tmp: &Path,
    ) -> bool {
        let events = self.raw.join(format!("{cell}.jsonl"));
        let mut args = vec!["-p", "--mode", "json", "--model", self.model];
        args.extend(PI_OFF);
        if let Some(p) = prompt_file {
            args.extend(["--append-system-prompt", p]);
        }
        args.extend(["--", prompt]);
        let scratch = bench::tmpdir(self.ctx);
        let env = [
            ("HOME", scratch.as_path()),
            ("PI_CODING_AGENT_DIR", self.iso),
            ("PI_OFFLINE", Path::new("1")),
        ];
        if !self.call("pi", &args, &env, &events) {
            return false;
        }
        let out = normalize_pi::run(&[events.to_string_lossy().into_owned()]);
        if !out.stderr.is_empty() {
            con.err(out.stderr.trim_end_matches('\n'));
        }
        out.code == 0 && crate::write(tmp, &out.stdout).is_ok()
    }

    fn cell(&self, con: &Console, arm: &str, id: &str, prompt: &str) {
        let out = self.raw.join(format!("{id}__{arm}.json"));
        // Write to a temp file and rename only on success, so a failed or
        // killed call never leaves a partial file that counts as cached.
        let tmp = self.raw.join(format!("{id}__{arm}.json.part"));
        if out.is_file() {
            con.say(&format!("  skip {id}/{arm} (cached)"));
            return;
        }
        con.say(&format!("  run  {id}/{arm}"));
        let prompt_file = self.iso.join(format!("{arm}.txt"));
        let prompt_file = (arm != "vanilla").then(|| prompt_file.to_string_lossy().into_owned());
        let ok = if self.pi {
            self.pi(
                con,
                &format!("{id}__{arm}"),
                prompt,
                prompt_file.as_deref(),
                &tmp,
            )
        } else {
            // No tools, matching Pi's --no-tools (#37): otherwise the model
            // tried Write or Bash, was denied, then wrote the code again.
            // --strict-mcp-config also drops account-level MCP connectors.
            let mut args = vec![
                "-p",
                prompt,
                "--model",
                self.model,
                "--output-format",
                "json",
            ];
            args.extend(["--tools", "", "--strict-mcp-config"]);
            if let Some(p) = &prompt_file {
                args.extend(["--append-system-prompt-file", p]);
            }
            let scratch = bench::tmpdir(self.ctx);
            let env = [("HOME", scratch.as_path()), ("CLAUDE_CONFIG_DIR", self.iso)];
            self.call("claude", &args, &env, &tmp)
        };
        if ok && std::fs::rename(&tmp, &out).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&tmp);
        con.say(&format!("    (call failed for {id}/{arm})"));
    }

    /// Runs `program` from the temporary directory with no stdin and its stdout in `to`, for at
    /// most 120 seconds; true when it exits 0.
    fn call(&self, program: &str, args: &[&str], env: &[(&str, &Path)], to: &Path) -> bool {
        let Ok(file) = File::create(to) else {
            return false;
        };
        let mut cmd = bench::command(self.ctx, program, env);
        cmd.args(args)
            .current_dir(bench::tmpdir(self.ctx))
            .stdin(Stdio::null())
            .stdout(file)
            .stderr(Stdio::null());
        let Ok(mut child) = cmd.spawn() else {
            return false;
        };
        let limits = Limits {
            timeout: Duration::from_secs(120),
            max_buffer: 0,
            kill: false,
        };
        let (status, timed_out) = bench::wait(&mut child, limits, &AtomicBool::new(false));
        !timed_out && status.success()
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
