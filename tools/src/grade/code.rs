// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Code answers: the fenced blocks, run on hidden cases under bubblewrap.

use super::{Verdict, fail};
use crate::Ctx;
use crate::bench::{self, Limits};
use crate::js::{self, stringify};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The fenced JavaScript or TypeScript blocks, joined by a blank line:
/// ```` /```(?:js|javascript|typescript|ts)?\s*\n([\s\S]*?)```/g ````.
fn extract_block(answer: &str) -> Option<String> {
    let mut blocks = Vec::new();
    let mut i = 0;
    while let Some(n) = answer[i..].find("```") {
        let at = i + n;
        if let Some((body, end)) = block_at(answer, at + 3) {
            blocks.push(body);
            i = end;
        } else {
            i = at + 1;
        }
    }
    (!blocks.is_empty()).then(|| blocks.join("\n\n"))
}

/// The body and end of a block whose opening backticks end at byte `p`.
fn block_at(text: &str, p: usize) -> Option<(&str, usize)> {
    for lang in ["js", "javascript", "typescript", "ts", ""] {
        let Some(rest) = text[p..].strip_prefix(lang) else {
            continue;
        };
        let q = text.len() - rest.len();
        let run = rest.find(|c| !js::is_space(c)).unwrap_or(rest.len());
        let Some(nl) = rest[..run].rfind('\n') else {
            continue;
        };
        let start = q + nl + 1;
        if let Some(close) = text[start..].find("```") {
            return Some((&text[start..start + close], start + close + 3));
        }
    }
    None
}

/// Whether byte `p` starts a line, for a `/m` pattern.
fn line_start(text: &str, p: usize) -> bool {
    text[..p].chars().next_back().is_none_or(bench::is_line_end)
}

/// `text.replace(/^<pattern>/gm, '')`, where `matcher` gives a match's end.
fn strip_lines(text: &str, matcher: impl Fn(&str, usize) -> Option<usize>) -> String {
    let (mut out, mut from, mut p) = (String::new(), 0, 0);
    while p < text.len() {
        if let Some(end) = line_start(text, p).then(|| matcher(text, p)).flatten() {
            out.push_str(&text[from..p]);
            (from, p) = (end, end);
        } else {
            p += text[p..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out + &text[from..]
}

/// The end of the whitespace run from `p`.
fn space(text: &str, p: usize) -> usize {
    text[p..]
        .find(|c| !js::is_space(c))
        .map_or(text.len(), |n| p + n)
}

/// `\s*<word>`, then the end of the match.
fn word_after_space(text: &str, p: usize, word: &str) -> Option<usize> {
    let q = space(text, p);
    text[q..].starts_with(word).then_some(q + word.len())
}

/// `\s+`, then its end.
fn some_space(text: &str, p: usize) -> Option<usize> {
    let q = space(text, p);
    (q > p).then_some(q)
}

/// `.*$`: to the end of the line.
fn line_end(text: &str, p: usize) -> usize {
    text[p..]
        .find(bench::is_line_end)
        .map_or(text.len(), |n| p + n)
}

/// Normalises ESM exports and imports away; the harness calls the function by name.
fn clean_source(src: &str) -> String {
    let src = strip_lines(src, |t, p| {
        let q = some_space(t, word_after_space(t, p, "export")?)?;
        some_space(t, word_after_space(t, q, "default")?)
    });
    let src = strip_lines(&src, |t, p| {
        let q = some_space(t, word_after_space(t, p, "export")?)?;
        let declares = ["function", "const", "let", "var", "class"]
            .iter()
            .any(|w| {
                t[q..]
                    .strip_prefix(w)
                    .is_some_and(|r| !r.chars().next().is_some_and(js::is_word))
            });
        declares.then_some(q)
    });
    let src = strip_lines(&src, |t, p| {
        Some(line_end(t, word_after_space(t, p, "module.exports")?))
    });
    strip_lines(&src, |t, p| {
        let q = word_after_space(t, p, "import")?;
        let c = t[q..].chars().next().filter(|&c| js::is_space(c))?;
        Some(line_end(t, q + c.len_utf8()))
    })
}

/// No network, no capabilities, no inherited environment.
const ISOLATE: [&str; 6] = [
    "--unshare-all",
    "--die-with-parent",
    "--new-session",
    "--cap-drop",
    "ALL",
    "--clearenv",
];

/// A fresh /dev and /proc, an empty 64 MiB /tmp to work in, and /bench.
const SCRATCH: [&str; 12] = [
    "--dev", "/dev", "--proc", "/proc", "--size", "67108864", "--tmpfs", "/tmp", "--chdir", "/tmp",
    "--dir", "/bench",
];

/// bubblewrap's arguments up to and including the program, Node: the system
/// directories, Node and the cell runner read-only, and nothing else.
fn sandbox_args(node: &str, cell: &str) -> Vec<String> {
    let mut args: Vec<&str> = ISOLATE.to_vec();
    let system = ["/usr", "/bin", "/lib", "/lib64"]
        .into_iter()
        .filter(|d| Path::new(d).exists());
    args.extend(system.flat_map(|dir| ["--ro-bind", dir, dir]));
    args.extend(SCRATCH);
    args.extend([
        "--ro-bind",
        node,
        node,
        "--ro-bind",
        cell,
        "/bench/grade-cell.js",
        node,
    ]);
    args.into_iter().map(String::from).collect()
}

/// Runs code answers: bubblewrap, Node and the cell runner, checked once.
pub(super) struct Sandbox<'a> {
    pub(super) ctx: &'a Ctx,
    pub(super) bwrap: Option<PathBuf>,
    pub(super) cell: PathBuf,
    /// bubblewrap and its arguments up to the program, once it has started.
    pub(super) ready: Option<(PathBuf, Vec<String>)>,
}

impl Sandbox<'_> {
    /// Once per run, before the first code answer: stop rather than record
    /// every code cell as failed when bubblewrap is missing or cannot build
    /// the sandbox.
    fn check(&mut self) -> Result<(PathBuf, Vec<String>), String> {
        if let Some(ready) = &self.ready {
            return Ok(ready.clone());
        }
        let Some(bwrap) = self.bwrap.clone() else {
            return Err("quality-grade runs model-written code only under bubblewrap (bwrap): use Linux, or WSL on Windows".into());
        };
        let limits = Limits {
            timeout: Duration::from_secs(10),
            max_buffer: 1 << 20,
            kill: false,
        };
        // The binary the old grader ran as, `process.execPath`: a version
        // manager's shim on PATH resolves to it, and only it can be bound.
        let node = bench::exec(
            bench::command(self.ctx, "node", &[]).args(["-p", "process.execPath"]),
            b"",
            limits,
        );
        if !node.ok() {
            return Err("quality-grade runs code answers with Node.js: put node on PATH".into());
        }
        let args = sandbox_args(js::trim(&node.stdout), &self.cell.to_string_lossy());
        let r = bench::exec(
            bench::command(self.ctx, &bwrap, &[])
                .args(&args)
                .args(["-e", "process.stdout.write('ok')"]),
            b"",
            limits,
        );
        if r.stdout != "ok" {
            let why = r
                .sync_error(&bwrap)
                .unwrap_or_else(|| js::trim(&r.stderr).to_owned());
            return Err(format!(
                "bubblewrap could not start the grading sandbox: {why}"
            ));
        }
        self.ready = Some((bwrap, args));
        Ok(self.ready.clone().expect("just set"))
    }
}

pub(super) fn grade_code(
    item: &Value,
    answer: &str,
    sandbox: &mut Sandbox,
) -> Result<Verdict, String> {
    let Some(src) = extract_block(answer) else {
        return Ok(fail("no code block"));
    };
    let cleaned = clean_source(&src);
    let (bwrap, args) = sandbox.check()?;
    let cases = item
        .get("cases")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // The sandbox gets the arguments only: the expected values stay here, so
    // an answer that escapes vm and writes its own stdout can claim outputs,
    // never a pass.
    let input = json!({
        "fn": item.get("fn").cloned().unwrap_or(Value::Null),
        "args": cases.iter().map(|c| c.get(0).cloned().unwrap_or(Value::Null)).collect::<Vec<_>>(),
        "cleaned": cleaned,
    });
    // SIGKILL, because an answer can catch SIGTERM; --die-with-parent then ends it.
    let limits = Limits {
        timeout: Duration::from_millis(3000 * (cases.len() as u64 + 2)),
        max_buffer: 1 << 20,
        kill: true,
    };
    let r = bench::exec(
        bench::command(sandbox.ctx, &bwrap, &[])
            .args(&args)
            .arg("/bench/grade-cell.js"),
        stringify(&input, 0).as_bytes(),
        limits,
    );
    // A killed answer fails, even if it printed outputs before it hung.
    if let Some(why) = r.sync_error(&bwrap).or_else(|| r.signal()) {
        return Ok(fail(format!("sandbox: {why}")));
    }
    let parsed = js::keep_lone(&r.stdout).and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let Some(out) = parsed else {
        let last = js::trim(&r.stderr).rsplit('\n').next().unwrap_or_default();
        return Ok(fail(format!("sandbox: {last}")));
    };
    Ok(verdict(&cases, &out))
}

/// Compares the sandbox's reported outputs with the expected values, case by case.
fn verdict(cases: &[Value], out: &Value) -> Verdict {
    if let Some(Value::String(why)) = out.get("why") {
        return fail(why.clone());
    }
    let none = Vec::new();
    let got = out.get("got").and_then(Value::as_array).unwrap_or(&none);
    let show = |v: Option<&Value>| v.map_or_else(|| "undefined".into(), |v| stringify(v, 0));
    for (i, case) in cases.iter().enumerate() {
        let (a, want) = (show(case.get(0)), case.get(1).map(|w| stringify(w, 0)));
        let Some(g) = got.get(i) else {
            return fail(match out.get("threw") {
                Some(Value::String(threw)) => format!("threw on {a}: {threw}"),
                _ => format!("sandbox: no output for {a}"),
            });
        };
        if want.as_ref().is_none_or(|w| g.as_str() != Some(w)) {
            let want = want.unwrap_or_else(|| "undefined".into());
            return fail(format!("{a} -> {} want {want}", js::string(Some(g))));
        }
    }
    Verdict {
        pass: true,
        clean: true,
        why: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_blocks_and_exports_are_found() {
        assert_eq!(
            extract_block("```js\na\n```\nx\n```\nb\n```").as_deref(),
            Some("a\n\n\nb\n")
        );
        assert_eq!(
            extract_block("```javascript  \n \na```").as_deref(),
            Some("a")
        );
        assert_eq!(extract_block("```ts\nt```").as_deref(), Some("t"));
        assert_eq!(extract_block("```typescript\nt```").as_deref(), Some("t"));
        assert_eq!(extract_block("```jsx\nx\n```\ny```").as_deref(), Some("y"));
        assert_eq!(extract_block("```js\nnever closed"), None);
        assert_eq!(extract_block("plain"), None);
        let src = "import x from 'y';\nexport default function f() {}\nexport const g = 1;\nexport constant;\n  module.exports = f;\n\nimport\nz\nexport\n default\n h";
        assert_eq!(
            clean_source(src),
            "\nfunction f() {}\nconst g = 1;\nexport constant;\n\nh"
        );
        assert_eq!(clean_source("importx\nexport let"), "importx\nlet");
        assert_eq!(clean_source("export function"), "function");
    }

    #[test]
    fn the_sandbox_binds_only_system_directories_that_exist() {
        let args = sandbox_args("/n", "/c");
        let bound: Vec<&str> = args
            .windows(3)
            .filter(|w| w[0] == "--ro-bind" && w[1] == w[2])
            .map(|w| w[1].as_str())
            .collect();
        let mut want: Vec<&str> = ["/usr", "/bin", "/lib", "/lib64"]
            .into_iter()
            .filter(|d| Path::new(d).exists())
            .collect();
        want.push("/n");
        assert_eq!(bound, want);
        assert!(
            args.ends_with(&["--ro-bind", "/c", "/bench/grade-cell.js", "/n"].map(String::from))
        );
    }

    #[test]
    fn verdicts_compare_outputs_case_by_case() {
        let cases = vec![json!([[1], 2]), json!([[2], "a"])];
        assert!(verdict(&cases, &json!({ "got": ["2", "\"a\""] })).pass);
        assert_eq!(verdict(&cases, &json!({ "why": "eval: x" })).why, "eval: x");
        assert_eq!(
            verdict(&cases, &json!({ "got": ["3"] })).why,
            "[1] -> 3 want 2"
        );
        assert_eq!(
            verdict(&cases, &json!({ "got": [2] })).why,
            "[1] -> 2 want 2"
        );
        assert_eq!(
            verdict(&cases, &json!({ "got": ["2"], "threw": "boom" })).why,
            "threw on [2]: boom"
        );
        assert_eq!(
            verdict(&cases, &json!(null)).why,
            "sandbox: no output for [1]"
        );
        assert_eq!(
            verdict(&[json!([])], &json!({ "got": [null] })).why,
            "undefined -> null want undefined"
        );
    }
}
