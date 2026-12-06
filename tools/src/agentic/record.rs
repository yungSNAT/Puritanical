// SPDX-License-Identifier: Apache-2.0 AND MIT

//! What a cell records: the agent's stream, its compression and its changes.

use crate::bench;
use crate::js::{self, json_num};
use serde_json::{Map, Value, json};
use std::path::Path;

/// One file's non-blank line count and its text, which stands for its hash.
pub(super) struct Stat {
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
pub(super) fn snapshot(root: &Path) -> Vec<(String, Stat)> {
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

pub(super) fn record_run(rec: &mut Map<String, Value>, stdout: &str) {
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

pub(super) fn record_compression(rec: &mut Map<String, Value>, cfg: &Path) {
    let stats = js::read_json(&cfg.join(".puritanical-compress-stats.json")).unwrap_or_default();
    rec.insert("compressed_chars".into(), or_zero(&stats, "savedChars"));
    rec.insert("compress_events".into(), or_zero(&stats, "events"));
}

/// A usage-limit refusal is not a measurement. Writing it would score as "the
/// agent changed nothing", which is how a limit hit mid-suite once produced
/// 89 fake failures.
pub(super) fn limit_hit(rec: &Map<String, Value>) -> bool {
    !js::truthy(rec.get("out_tokens"))
        || bench::refusal(
            rec.get("answer")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
}

pub(super) fn record_changes(rec: &mut Map<String, Value>, repo: &Path, before: &[(String, Stat)]) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js::stringify;

    #[test]
    fn summaries_and_blocks_follow_the_old_records() {
        assert_eq!(
            summarize(&json!({ "command": "npm test", "path": "x" })),
            "npm test"
        );
        assert_eq!(summarize(&json!({ "pattern": "fn main" })), "fn main");
        assert_eq!(
            summarize(&json!({ "file_path": "/a/b.js", "offset": 10 })),
            "b.js [10+]"
        );
        assert_eq!(
            summarize(&json!({ "file_path": "/a/b.js", "limit": 5 })),
            "b.js [1+5]"
        );
        assert_eq!(
            summarize(&json!({ "file_path": "/", "path": "src" })),
            "src"
        );
        assert_eq!(
            summarize(&json!({ "command": "x".repeat(150) })),
            "x".repeat(100)
        );
        let mut calls = Vec::new();
        record_block(
            &mut calls,
            &json!({ "type": "tool_use", "name": "Read", "input": { "file_path": "a.js" } }),
        );
        record_block(
            &mut calls,
            &json!({ "type": "tool_result", "content": [{ "text": "ab" }, { "x": 1 }], "is_error": true }),
        );
        record_block(
            &mut calls,
            &json!({ "type": "tool_result", "content": "ignored" }),
        );
        record_block(&mut calls, &json!({ "type": "tool_use" }));
        record_block(&mut calls, &json!({ "type": "tool_result", "content": 5 }));
        assert_eq!(
            Value::Array(calls.into_iter().map(Value::Object).collect()),
            json!([{ "tool": "Read", "input": "a.js", "chars": 2, "error": true }, { "input": "", "chars": 0 }])
        );
    }

    #[test]
    fn a_run_record_holds_totals_calls_and_prompts() {
        let norm = |v: &Value| serde_json::from_str::<Value>(&stringify(v, 0)).unwrap();
        let stream = [
            json!({ "type": "assistant", "message": { "id": "a", "usage": { "input_tokens": 1, "cache_read_input_tokens": 2 }, "content": [] } }),
            json!({ "type": "assistant", "message": { "id": "b", "usage": { "input_tokens": 5 } } }),
            json!({ "type": "assistant", "message": { "id": "a", "usage": { "input_tokens": 4 } } }),
            json!({ "type": "assistant", "message": { "id": {}, "usage": { "input_tokens": 1 } } }),
            json!({ "type": "assistant", "message": { "id": {}, "usage": { "input_tokens": 1 } } }),
            json!({ "type": "result", "result": " done ", "usage": { "output_tokens": 7, "input_tokens": 3 }, "total_cost_usd": 0.5, "num_turns": 2 }),
        ]
        .map(|v| v.to_string())
        .join("\n");
        let mut rec = Map::new();
        record_run(&mut rec, &format!("{stream}\nnot json"));
        assert_eq!(
            norm(&Value::Object(rec.clone())),
            json!({ "out_tokens": 7, "input_tokens": 3, "cost_usd": 0.5, "turns": 2, "answer": "done", "tool_calls": [], "request_prompts": [4, 5, 1, 1] })
        );
        assert!(!limit_hit(&rec));
        let mut rec = Map::new();
        record_run(&mut rec, r#"{"type":"result","usage":{}}"#);
        assert_eq!(
            norm(&Value::Object(rec.clone())),
            json!({ "input_tokens": 0, "cost_usd": 0, "turns": 0, "answer": "", "tool_calls": [], "request_prompts": [] })
        );
        assert!(limit_hit(&rec));
        let mut rec = Map::new();
        record_run(&mut rec, "");
        assert_eq!(rec["out_tokens"], json!(0));
    }
}
