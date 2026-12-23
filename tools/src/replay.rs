// SPDX-License-Identifier: Apache-2.0

//! `replay`: the compressor replayed over local Claude Code or Pi transcripts,
//! deterministic and free. A port of `benchmarks/replay-compress.js`.
//!
//! A repeat is found by comparing a result with the tool's previous one, not
//! by SHA-256: the same result, no dependency. The report differs from the
//! script's in 11 ways:
//!
//! 1. A line holding a code point reserved for lone surrogates is skipped, as
//!    an unparsable line is.
//! 2. A line nested 128 levels or deeper, or holding a number outside the
//!    double range (`1e999`), is skipped too; `JSON.parse` accepted both. When
//!    it is a `tool_use`, its result is counted under `?`.
//! 3. The filters read the user name from `USER` or `USERNAME`, not the OS.
//! 4. A default root is printed as built, where `path.join` normalised it.
//! 5. A limit above 2^53 prints exactly, and one of 2^64 or more prints as
//!    `18446744073709551615`; the script printed the nearest double (`1e+23`).
//! 6. A `null` line or content block and a numeric tool name crashed the
//!    script, and a numeric `text` made it print `n/a`. The `null` is skipped,
//!    the result is counted under `?` and the `text` counts as 0.
//! 7. A directory is read in byte order. The script used the file system's, so
//!    on Windows tools that tie on characters saved may print in another order.
//! 8. With `HOME` (`USERPROFILE` on Windows) unset, the default root is under
//!    `.`; the script asked the operating system.
//! 9. A transcript too long for one JavaScript string (about 512 MiB) is
//!    read; the script skipped it silently.
//! 10. PowerShell results use the hook's allowlist and command checks.
//! 11. A repeat must fit uncut in the same context, including after compaction.

mod helpers;

use crate::hooks::compress::{DEFAULT_MAX_CHARS, is_complete, powershell_command, same_context};
use crate::{Ctx, Out, js};
use helpers::{allowed, contains, content_chars, extract, group, parse_int, pct, text_len, units};
use puritanical_core::compress::{compress, duplicate_marker, scrub};
use puritanical_core::filters::filter_command;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The hook's thresholds (`hooks/puritanical-compress-output.js`).
const SCRUB_MIN: usize = 1024;
const MIN_WIN: usize = 64;
const DEDUP_MIN: usize = 2048;

/// Each tool's previous output, and whether this result can repeat it.
type Last<'a> = (&'a mut HashMap<String, String>, bool);

#[derive(Clone, Copy)]
struct Limits {
    max_chars: usize,
    head_lines: usize,
    tail_lines: usize,
}

/// Before and after, in characters.
#[derive(Default)]
struct Stat {
    outputs: f64,
    before: f64,
    after: f64,
}

#[derive(Default)]
struct Totals {
    results: f64,
    chars: f64,
    eligible: f64,
    before: f64,
    after: f64,
    salvaged: f64,
    dedup: f64,
    dedup_chars: f64,
    failed_big: f64,
    failed_big_chars: f64,
}

struct Replay<'a> {
    ctx: &'a Ctx,
    pi: bool,
    limits: Limits,
    me: Option<Vec<u16>>,
    session_chars: f64,
    totals: Totals,
    skipped: Vec<(String, f64)>,
    by_tool: Vec<(String, Stat)>,
}

#[must_use]
pub fn run(ctx: &Ctx, rest: &[String]) -> Out {
    let pi = rest.first().is_some_and(|a| a == "pi");
    let skip = usize::from(pi || rest.first().is_some_and(|a| a == "claude"));
    let root = rest
        .get(skip)
        .filter(|a| !a.is_empty())
        .map_or_else(|| default_root(ctx, pi), PathBuf::from);
    let env_int = |key: &str, fallback| {
        ctx.var(key)
            .and_then(parse_int)
            .filter(|&n| n > 0)
            .unwrap_or(fallback)
    };
    let mut replay = Replay {
        ctx,
        pi,
        limits: Limits {
            max_chars: env_int("PURITANICAL_COMPRESS_MAX_CHARS", DEFAULT_MAX_CHARS),
            head_lines: env_int("PURITANICAL_COMPRESS_HEAD_LINES", 60),
            tail_lines: env_int("PURITANICAL_COMPRESS_TAIL_LINES", 40),
        },
        me: ctx
            .var("USER")
            .or_else(|| ctx.var("USERNAME"))
            .map(|u| u.encode_utf16().collect()),
        session_chars: 0.0,
        totals: Totals::default(),
        skipped: Vec::new(),
        by_tool: Vec::new(),
    };
    replay.walk(&root);
    replay.report(&root)
}

/// The harness's own session directory.
fn default_root(ctx: &Ctx, pi: bool) -> PathBuf {
    let home = || {
        PathBuf::from(
            ctx.var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .unwrap_or("."),
        )
    };
    if pi {
        ctx.var("PI_CODING_AGENT_SESSION_DIR").map_or_else(
            || {
                ctx.var("PI_CODING_AGENT_DIR")
                    .map_or_else(|| home().join(".pi").join("agent"), PathBuf::from)
                    .join("sessions")
            },
            PathBuf::from,
        )
    } else {
        ctx.var("CLAUDE_CONFIG_DIR")
            .map_or_else(|| home().join(".claude"), PathBuf::from)
            .join("projects")
    }
}

/// Whether a tool result is one whole string, which a later one can repeat.
fn is_plain(entry: &Value, block: &Value) -> bool {
    block["content"].is_string() && is_complete(entry) && is_complete(block)
}

impl Replay<'_> {
    fn walk(&mut self, dir: &Path) {
        let Ok(names) = js::read_dir(dir) else { return };
        for name in names {
            let file = dir.join(&name);
            if std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_dir()) {
                self.walk(&file);
            } else if name.ends_with(".jsonl") {
                self.scan(&file);
            }
        }
    }

    fn scan(&mut self, file: &Path) {
        // An unreadable file has no lines.
        let bytes = std::fs::read(file).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let entries = text
            .split('\n')
            .filter_map(|l| serde_json::from_str::<Value>(&js::keep_lone(l)?).ok());
        if self.pi {
            self.scan_pi(entries);
        } else {
            self.scan_claude(entries);
        }
    }

    fn scan_claude(&mut self, entries: impl Iterator<Item = Value>) {
        let mut names: HashMap<String, String> = HashMap::new();
        let mut commands: HashMap<String, String> = HashMap::new();
        let mut last: HashMap<String, String> = HashMap::new();
        for entry in entries {
            if entry["subtype"] == "compact_boundary" {
                last.clear();
            }
            let content = entry.get("message").and_then(|m| m.get("content"));
            let blocks = match content {
                Some(Value::String(s)) => {
                    self.session_chars += js::len(s) as f64;
                    continue;
                }
                Some(Value::Array(blocks)) => blocks,
                _ => continue,
            };
            for block in blocks {
                let id = js::string(block.get("id"));
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => self.session_chars += text_len(block),
                    Some("tool_use") => {
                        // A repeated id replaces both, as in the script.
                        let name = block.get("name").and_then(Value::as_str);
                        names.insert(id.clone(), name.unwrap_or_default().into());
                        let command = block.get("input").and_then(|i| i.get("command"));
                        match command.and_then(Value::as_str) {
                            Some(c) => commands.insert(id, c.into()),
                            None => commands.remove(&id),
                        };
                    }
                    Some("tool_result") => {
                        let id = js::string(block.get("tool_use_id"));
                        let name = names.get(&id).filter(|n| !n.is_empty());
                        let failed = block.get("is_error") == Some(&Value::Bool(true));
                        let text = block.get("content").and_then(extract);
                        let here = same_context(&entry) && same_context(block);
                        let plain = is_plain(&entry, block);
                        self.account(
                            name.map_or("?", String::as_str),
                            text.as_deref(),
                            here.then_some((&mut last, plain)),
                            failed,
                            commands.get(&id).map(String::as_str),
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn scan_pi(&mut self, entries: impl Iterator<Item = Value>) {
        for entry in entries {
            let kind = entry.get("type").and_then(Value::as_str);
            let message = entry.get("message").filter(|m| js::truthy(Some(m)));
            if kind == Some("custom_message") {
                self.session_chars += content_chars(entry.get("content"));
            } else if matches!(kind, Some("compaction" | "branch_summary")) {
                let summary = entry.get("summary").filter(|s| js::truthy(Some(s)));
                self.session_chars += summary.map_or(0.0, |s| js::len(&js::string(Some(s))) as f64);
            } else if let (Some("message"), Some(message)) = (kind, message) {
                let content = message.get("content");
                if message.get("role").and_then(Value::as_str) == Some("toolResult") {
                    // Stored Pi content is already capped at 50KB/2000 lines, so the
                    // savings are marginal over that. Dedup stays off: JSONL order
                    // cannot rebuild the order parallel calls finished in. A failed
                    // result counts too, as Pi still runs the hook on a thrown error.
                    let name = message.get("toolName").and_then(Value::as_str);
                    let text = content.and_then(extract);
                    self.account(
                        name.filter(|n| !n.is_empty()).unwrap_or("?"),
                        text.as_deref(),
                        None,
                        false,
                        None,
                    );
                } else {
                    self.session_chars += content_chars(content);
                }
            }
        }
    }

    fn stat(&mut self, name: &str) -> &mut Stat {
        let at = self.by_tool.iter().position(|(n, _)| n == name);
        let at = at.unwrap_or_else(|| {
            self.by_tool.push((name.into(), Stat::default()));
            self.by_tool.len() - 1
        });
        &mut self.by_tool[at].1
    }

    /// Adds a result's size before and after to its tool's row.
    fn record(&mut self, name: &str, before: f64, after: f64) {
        let stat = self.stat(name);
        stat.outputs += 1.0;
        stat.before += before;
        stat.after += after;
    }

    /// Adds a big output left alone to its tool's total.
    fn skip(&mut self, name: &str, size: f64) {
        match self.skipped.iter_mut().find(|(n, _)| n == name) {
            Some((_, chars)) => *chars += size,
            None => self.skipped.push((name.into(), size)),
        }
    }

    /// Whether `text` repeats the tool's previous output, which counts as a
    /// saving; otherwise it becomes the previous output, or ends the repeat
    /// when it cannot be repeated.
    fn repeats(&mut self, name: &str, text: &[u16], last: Option<Last<'_>>) -> bool {
        let Some((last, plain)) = last else {
            return false;
        };
        if self.ctx.var("PURITANICAL_COMPRESS_DEDUP") == Some("0") || text.len() < DEDUP_MIN {
            return false;
        }
        // As UTF-8, where each lone surrogate is U+FFFD, as the script and the hook compare.
        let utf8 = String::from_utf16_lossy(text);
        let same = last.get(name) == Some(&utf8);
        if !plain || text.len() > self.limits.max_chars.min(DEFAULT_MAX_CHARS) {
            if !same {
                last.remove(name);
            }
            return false;
        }
        if !same {
            last.insert(name.into(), utf8);
            return false;
        }
        let size = text.len() as f64;
        let marker = duplicate_marker(&units(name), text, false).len() as f64;
        self.totals.dedup += 1.0;
        self.totals.dedup_chars += size - marker;
        self.record(name, size, marker);
        true
    }

    /// Counts one tool result. `last` is given when repeats are to be found.
    fn account(
        &mut self,
        name: &str,
        text: Option<&str>,
        last: Option<Last<'_>>,
        failed: bool,
        command: Option<&str>,
    ) {
        let text = units(text.unwrap_or_default());
        let size = text.len() as f64;
        self.session_chars += size;
        self.totals.results += 1.0;
        self.totals.chars += size;
        if text.is_empty() {
            return;
        }
        let big = text.len() > self.limits.max_chars;
        let allowed = allowed(self.ctx, name, self.pi);
        if failed || !allowed {
            // No hook can shrink a big failed call (Claude Code hands it to
            // `PostToolUseFailure`, whose output can only add context) or a
            // big output from a tool off the list.
            if big && !failed {
                self.skip(name, size);
            } else if big && allowed {
                self.totals.failed_big += 1.0;
                self.totals.failed_big_chars += size;
            }
            return;
        }
        if self.repeats(name, &text, last) {
            return;
        }
        let command = if name.eq_ignore_ascii_case("powershell") {
            command.and_then(powershell_command)
        } else {
            command
        };
        let Some(output) = self.transform(&text, command) else {
            return;
        };
        let after = output.len() as f64;
        self.totals.eligible += 1.0;
        self.totals.before += size;
        self.totals.after += after;
        self.record(name, size, after);
        if contains(&output, "error-like line(s) below")
            || contains(&output, "error-like lines (limit)")
        {
            self.totals.salvaged += 1.0;
        }
    }

    /// Filter, scrub and elide `text`; `None` when that is no meaningful win.
    fn transform(&self, text: &[u16], command: Option<&str>) -> Option<Vec<u16>> {
        let ctx = self.ctx;
        let filtered = command
            .filter(|c| !js::trim(c).is_empty())
            .filter(|_| ctx.var("PURITANICAL_COMPRESS_FILTERS") != Some("0"))
            .and_then(|c| filter_command(&units(c), text, self.me.as_deref()))
            .filter(|f| !f.is_empty());
        let mut t = filtered.unwrap_or_else(|| text.to_vec());
        if t == text && text.len() <= SCRUB_MIN {
            return None;
        }
        // A command filter's win counts at any size; MIN_WIN gates the generic tiers.
        let by_filter = t.len() < text.len();
        if t.len() > SCRUB_MIN && ctx.var("PURITANICAL_COMPRESS_SCRUB") != Some("0") {
            t = scrub(&t);
        }
        let Limits {
            max_chars,
            head_lines,
            tail_lines,
        } = self.limits;
        if t.len() > max_chars {
            t = compress(&t, max_chars, head_lines, tail_lines, None).unwrap_or(t);
        }
        (text.len() >= t.len() + MIN_WIN || (by_filter && t.len() < text.len())).then_some(t)
    }

    fn report(&self, root: &Path) -> Out {
        let l = self.limits;
        let mut out = Out::default();
        out.say(format!(
            "chisle-compress replay ({}) \u{2014} maxChars={}, head={}, tail={}",
            if self.pi { "pi" } else { "claude" },
            l.max_chars,
            l.head_lines,
            l.tail_lines
        ));
        out.say(format!("transcript root: {}", root.display()));
        if self.pi {
            out.say("baseline: persisted Pi output after native 50KB/2000-line truncation (marginal savings)");
        }
        out.say("");
        self.figures(&mut out);
        self.tables(&mut out);
        out
    }

    fn figures(&self, out: &mut Out) {
        let t = &self.totals;
        let saved = t.before - t.after + t.dedup_chars;
        out.say(format!(
            "tool_results scanned:        {}  ({} chars)",
            group(t.results),
            group(t.chars)
        ));
        out.say(format!(
            "scrubbed/elided outputs:     {}  ({} \u{2192} {} chars)",
            group(t.eligible),
            group(t.before),
            group(t.after)
        ));
        out.say(format!(
            "deduped repeat outputs:      {}  ({} chars)",
            group(t.dedup),
            group(t.dedup_chars)
        ));
        out.say(format!(
            "saved:                       {} chars (~{} tokens)",
            group(saved),
            group(js::round(saved / 4.0))
        ));
        out.say(format!(
            "  = {} of all tool output, {} of all session content",
            pct(saved, t.chars),
            pct(saved, self.session_chars)
        ));
        out.say(format!(
            "outputs with error lines salvaged from the cut: {}",
            js::num(t.salvaged)
        ));
        if t.failed_big > 0.0 {
            out.say(format!(
                "big failed outputs, unreachable: {}  ({} chars; failed calls go to PostToolUseFailure, which cannot rewrite output)",
                group(t.failed_big),
                group(t.failed_big_chars)
            ));
        }
    }

    /// The per-tool rows, then the big outputs left alone, each by size.
    fn tables(&self, out: &mut Out) {
        out.say("\nper-tool breakdown (incl. dedup):");
        let mut tools: Vec<_> = self.by_tool.iter().collect();
        tools.sort_by(|a, b| {
            let gain = |s: &Stat| s.before - s.after;
            gain(&b.1).total_cmp(&gain(&a.1))
        });
        for (name, s) in tools {
            out.say(format!(
                "  {} {} outputs  {} \u{2192} {} chars  saved {} chars",
                js::pad(name, 20, false),
                group(s.outputs),
                group(s.before),
                group(s.after),
                group(s.before - s.after)
            ));
        }
        let mut skipped: Vec<_> = self.skipped.iter().collect();
        skipped.sort_by(|a, b| b.1.total_cmp(&a.1));
        if !skipped.is_empty() {
            out.say("\nbig outputs NOT touched (correctness allowlist):");
            for (name, chars) in skipped {
                out.say(format!(
                    "  {} {} chars",
                    js::pad(name, 20, false),
                    group(*chars)
                ));
            }
        }
    }
}
