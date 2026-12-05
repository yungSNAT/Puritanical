// SPDX-License-Identifier: Apache-2.0

//! `evals`: for each task in `evals/tasks.tsv`, the bytes an agent reads
//! through Puritanical's tools against the plain read, written to
//! `evals/results.md`. No model, network or clock goes into that file, so
//! `--check` compares it byte for byte. Timings go to stdout only.

use crate::replay::{Limits, shrink};
use crate::report::{commas, saved};
use crate::{Ctx, Out, mcp, sync_file};
use serde_json::json;
use std::cmp::Ordering;
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

const RERUN: &str =
    "cargo run --release --quiet --locked --manifest-path tools/Cargo.toml -- evals";
/// Timed runs per task and side; the median is printed.
const RUNS: usize = 25;

/// One line of `tasks.tsv`: the file under `tasks/`, the tool, the command
/// (`Bash` only), what the agent wants and the facts that want needs.
struct Task {
    file: String,
    tool: String,
    command: String,
    purpose: String,
    needs: Vec<String>,
}

#[must_use]
pub fn run(root: &Path, check: bool) -> Out {
    let dir = root.join("evals");
    let measured = read_tasks(&dir).and_then(|tasks| {
        // Canonical, as the MCP tools compare each opened file with it.
        let tasks_dir =
            (dir.join("tasks").canonicalize()).map_err(|e| format!("evals/tasks: {e}"))?;
        let sizes = tasks
            .iter()
            .map(|t| measure(&tasks_dir, t))
            .collect::<Result<Vec<_>, String>>()?;
        Ok((tasks, tasks_dir, sizes))
    });
    let (tasks, tasks_dir, sizes) = match measured {
        Ok(m) => m,
        Err(e) => return Out::fail(e),
    };
    let stale = format!("evals/results.md is stale. Run: {RERUN}");
    if let Some(fail) = sync_file(
        &dir.join("results.md"),
        &table(&tasks, &sizes),
        check,
        &stale,
    ) {
        return fail;
    }
    let mut out = Out::default();
    if check {
        out.say("evals/results.md in sync.");
        return out;
    }
    out.say(format!("wrote evals/results.md\n\nMedian of {RUNS} runs, microseconds to produce what the agent reads:\n"));
    out.say("| Task | Plain | Puritanical |\n|---|--:|--:|");
    for t in &tasks {
        let plain = median(|| drop(plain(&tasks_dir, t)));
        let ours = median(|| drop(ours(&tasks_dir, t)));
        out.say(format!("| {} | {plain} | {ours} |", t.file));
    }
    out
}

fn read_tasks(dir: &Path) -> Result<Vec<Task>, String> {
    let text = std::fs::read_to_string(dir.join("tasks.tsv"))
        .map_err(|e| format!("evals/tasks.tsv: {e}"))?;
    let mut tasks = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [file, tool, command, purpose, needs @ ..] = &fields[..] else {
            return Err(format!(
                "evals/tasks.tsv line {}: fewer than 4 tab-separated fields",
                n + 1
            ));
        };
        tasks.push(Task {
            file: (*file).into(),
            tool: (*tool).into(),
            command: (*command).into(),
            purpose: (*purpose).into(),
            needs: needs.iter().map(|&n| n.into()).collect(),
        });
    }
    Ok(tasks)
}

/// `s` with each run of spaces and tabs as one: layout is not content.
fn squeeze(s: &str) -> String {
    let words: Vec<&str> = s.split([' ', '\t']).filter(|w| !w.is_empty()).collect();
    words.join(" ")
}

/// Bytes of the plain read and of Puritanical's output, and how many needs
/// the latter drops. A need the plain read lacks is a fault in the task set.
fn measure(dir: &Path, t: &Task) -> Result<(usize, usize, usize), String> {
    let (plain, ours) = (plain(dir, t)?, ours(dir, t)?);
    let (have, kept) = (squeeze(&plain), squeeze(&ours));
    if let Some(n) = t.needs.iter().find(|n| !have.contains(&squeeze(n))) {
        return Err(format!(
            "evals/tasks/{}: the plain read lacks `{n}`",
            t.file
        ));
    }
    let dropped = t.needs.iter().filter(|n| !kept.contains(&squeeze(n)));
    Ok((plain.len(), ours.len(), dropped.count()))
}

/// The plain read: the whole file, or the command's raw output.
fn plain(dir: &Path, task: &Task) -> Result<String, String> {
    std::fs::read_to_string(dir.join(&task.file))
        .map_err(|e| format!("evals/tasks/{}: {e}", task.file))
}

/// What the agent reads through Puritanical: on a `Bash` task the output
/// hook's result (its defaults, no user name), else the MCP tool's text.
fn ours(dir: &Path, task: &Task) -> Result<String, String> {
    if task.tool == "Bash" {
        let raw = plain(dir, task)?;
        let text: Vec<u16> = raw.encode_utf16().collect();
        let ctx = Ctx {
            root: dir.to_path_buf(),
            env: std::collections::HashMap::new(),
        };
        return Ok(shrink(&ctx, None, Limits::HOOK, &text, Some(&task.command))
            .map_or(raw, |t| String::from_utf16_lossy(&t)));
    }
    let params = json!({"name": task.tool, "arguments": {"path": task.file}});
    let result = mcp::call(dir, &params).map_err(|(_, m, _)| format!("evals: {m}"))?;
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    if result["isError"] == true {
        return Err(format!("evals: {}: {text}", task.tool));
    }
    Ok(text.to_string())
}

fn median(mut f: impl FnMut()) -> u128 {
    let mut times: Vec<Duration> = (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .collect();
    times.sort_unstable();
    times[RUNS / 2].as_micros()
}

/// Bytes saved over 4, truncated toward zero: the token estimate.
fn tokens(before: usize, after: usize) -> String {
    let n = ((before as f64 - after as f64) / 4.0) as i64;
    let sign = if n < 0 { "-" } else { "" };
    format!("{sign}{}", commas(n.unsigned_abs()))
}

/// A row's byte cells: plain, Puritanical, the share and tokens saved.
fn bytes(before: usize, after: usize) -> String {
    let (b, a) = (commas(before as u64), commas(after as u64));
    format!(
        "{b} | {a} | {} | {}",
        saved(before, after),
        tokens(before, after)
    )
}

fn table(tasks: &[Task], sizes: &[(usize, usize, usize)]) -> String {
    let mut s = format!(
        "# Results\n\nGenerated by `{RERUN}` from [tasks.tsv](tasks.tsv); do not edit. \
         Sizes are UTF-8 bytes. Tokens are bytes \u{f7} 4, an estimate, not a count. \
         A row wins only if Puritanical's output is smaller and keeps every need.\n\n\
         | Task | Tool | Plain bytes | Puritanical bytes | Saved | Est. tokens saved | Needs kept | Result |\n\
         |---|---|--:|--:|--:|--:|--:|---|\n"
    );
    let (mut before, mut after, mut needs, mut lost, mut tally) = (0, 0, 0, 0, [0; 3]);
    for (t, &(b, a, dropped)) in tasks.iter().zip(sizes) {
        let tool = if t.tool == "Bash" {
            format!("output hook on `{}`", t.command)
        } else {
            format!("MCP `{}`", t.tool)
        };
        let (i, result) = match b.cmp(&a) {
            _ if dropped > 0 => (2, "loss"),
            Ordering::Greater => (0, "win"),
            Ordering::Equal => (1, "tie"),
            Ordering::Less => (2, "loss"),
        };
        tally[i] += 1;
        (before, after) = (before + b, after + a);
        (needs, lost) = (needs + t.needs.len(), lost + dropped);
        let _ = writeln!(
            s,
            "| {} ([{f}](tasks/{f})) | {tool} | {} | {} of {} | {result} |",
            t.purpose,
            bytes(b, a),
            t.needs.len() - dropped,
            t.needs.len(),
            f = t.file,
        );
    }
    let _ = writeln!(
        s,
        "| **All {} tasks** | | {} | {} of {needs} | {} won, {} tied, {} lost |",
        tasks.len(),
        bytes(before, after),
        needs - lost,
        tally[0],
        tally[1],
        tally[2],
    );
    s
}
