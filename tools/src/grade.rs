// SPDX-License-Identifier: Apache-2.0 AND MIT

//! Grades `benchmarks/quality/raw/*.json`.
//!
//! math: the required `ANSWER:` line must match the key exactly, after
//! stripping `$`, `,`, `%` and trailing zeros. No partial credit, no judge.
//! code: the fenced JavaScript blocks are extracted and the exported function
//! is called on unit tests the model never saw. All cases must pass.
//!
//! Reports accuracy per arm with a paired-item breakdown, plus output tokens,
//! so cost and correctness are read off the same run.
//!
//! Code answers run in `benchmarks/quality/grade-cell.js` under bubblewrap: no
//! network, read-only system directories, an empty `/tmp` and no inherited
//! environment. Node's own permission model is not a boundary against hostile
//! code, so there is no fallback without bubblewrap. The cell runner stays in
//! JavaScript because what it runs is JavaScript.

use crate::bench::{self, Limits};
use crate::js::{self, json_num, num, stringify, to_fixed};
use crate::stats::{fisher, fmt_p, wilson};
use crate::{Ctx, Out};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

const ARMS: [&str; 2] = ["vanilla", "chisle"];

/// Fixed paths, not a PATH lookup, so a planted bwrap cannot stand in for it.
const BWRAP: [&str; 2] = ["/usr/bin/bwrap", "/usr/local/bin/bwrap"];

/// Prints the tables, or every cell as JSON with `json`.
#[must_use]
pub fn run(ctx: &Ctx, json: bool) -> Out {
    let bwrap = BWRAP.iter().map(PathBuf::from).find(|p| p.exists());
    grade(ctx, json, bwrap)
}

fn grade(ctx: &Ctx, json: bool, bwrap: Option<PathBuf>) -> Out {
    let here = bench::root(ctx).join("benchmarks").join("quality");
    let mut sandbox = Sandbox {
        ctx,
        bwrap,
        cell: here.join("grade-cell.js"),
        ready: None,
    };
    let all = match load(&here, &ctx.raw_dir("benchmarks/quality/raw"), &mut sandbox) {
        Ok(rows) => rows,
        Err(message) => {
            return Out {
                stderr: message + "\n",
                code: 2,
                ..Out::default()
            };
        }
    };
    let key = |r: &Row, arm: &str| format!("{}|{}|{}|{arm}", r.suite, r.id, num(r.seed));
    let have: HashSet<String> = all.iter().map(|r| key(r, r.arm)).collect();
    let rows: Vec<&Row> = all
        .iter()
        .filter(|r| have.contains(&key(r, "vanilla")) && have.contains(&key(r, "chisle")))
        .collect();
    if rows.is_empty() {
        return Out::fail("no graded cells — run: puritanical-tools quality-run");
    }
    let agg = aggregate(&rows);
    let mut out = Out::default();
    if json {
        let agg: Map<String, Value> = agg.iter().map(|(k, a)| (k.clone(), a.json())).collect();
        let rows: Vec<Value> = rows.iter().map(|r| r.json()).collect();
        out.say(stringify(&json!({ "rows": rows, "agg": agg }), 2));
        return out;
    }
    accuracy(&mut out, &rows, &agg, all.len() - rows.len());
    significance(&mut out, &agg);
    disagreements(&mut out, &rows);
    failures(&mut out, &rows);
    out
}

/// One graded cell.
struct Row {
    suite: &'static str,
    id: String,
    arm: &'static str,
    seed: f64,
    tier: Value,
    pass: bool,
    clean: bool,
    why: String,
    /// `undefined` when the cell has usage without `output_tokens`.
    out: Option<Value>,
    chars: usize,
}

impl Row {
    fn tier(&self) -> String {
        format!("{} {}", self.suite, js::string(Some(&self.tier)))
    }

    fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("suite".into(), self.suite.into());
        m.insert("id".into(), self.id.clone().into());
        m.insert("arm".into(), self.arm.into());
        m.insert("seed".into(), json_num(self.seed));
        m.insert("tier".into(), self.tier.clone());
        m.insert("pass".into(), self.pass.into());
        m.insert("clean".into(), self.clean.into());
        m.insert("why".into(), self.why.clone().into());
        if let Some(out) = &self.out {
            m.insert("out".into(), out.clone());
        }
        m.insert("chars".into(), self.chars.into());
        Value::Object(m)
    }
}

/// A verdict: pass, format-clean, and why it failed.
struct Verdict {
    pass: bool,
    clean: bool,
    why: String,
}

fn fail(why: impl Into<String>) -> Verdict {
    Verdict {
        pass: false,
        clean: true,
        why: why.into(),
    }
}

// --- graders ---------------------------------------------------------------

/// Grades the value, not the formatting: strips currency and percent marks,
/// thousands separators and a trailing unit ("2 km/h" is "2"), then
/// normalises 3.60 to 3.6.
fn norm_num(s: &str) -> String {
    let t = js::trim(s).trim_start_matches('*').trim_end_matches('*');
    let t = t.strip_prefix(['$', '\u{20ac}', '\u{a3}']).unwrap_or(t);
    let t = t.strip_prefix('+').unwrap_or(t);
    let t: String = t
        .chars()
        .filter(|&c| c != ',' && !js::is_space(c))
        .collect();
    let Some(m) = fraction(&t).or_else(|| decimal(&t)) else {
        return t.to_lowercase();
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = m.strip_prefix('-').unwrap_or(m);
    let whole = unsigned.split_once('.').map_or(digits(unsigned), |_| false);
    let point = unsigned
        .split_once('.')
        .is_some_and(|(i, f)| digits(i) && digits(f));
    if point || whole {
        return num(m.parse().expect("ASCII decimal digits"));
    }
    m.to_owned()
}

/// `/^-?\d+\/\d+/`.
fn fraction(t: &str) -> Option<&str> {
    let sign = usize::from(t.starts_with('-'));
    let a = digit_run(&t[sign..]);
    if a == 0 || !t[sign + a..].starts_with('/') {
        return None;
    }
    let b = digit_run(&t[sign + a + 1..]);
    (b > 0).then(|| &t[..sign + a + 1 + b])
}

/// `/^-?\d*\.?\d+/`.
fn decimal(t: &str) -> Option<&str> {
    let sign = usize::from(t.starts_with('-'));
    let a = digit_run(&t[sign..]);
    let rest = &t[sign + a..];
    if let Some(frac) = rest.strip_prefix('.') {
        let b = digit_run(frac);
        if b > 0 {
            return Some(&t[..sign + a + 1 + b]);
        }
    }
    (a > 0).then(|| &t[..sign + a])
}

fn digit_run(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

/// Exact-format compliance: the reply ends with an ANSWER line carrying the
/// bare value and nothing else (no unit, no trailing prose).
fn is_clean(raw: &str, want: &str) -> bool {
    let t = js::trim(raw).trim_start_matches('*').trim_end_matches('*');
    let want = js::trim(want);
    t == want || t.strip_prefix('+') == Some(want)
}

/// The end of `ANSWER\s*:` (any case) starting at byte `k`.
fn answer_at(line: &str, k: usize) -> Option<usize> {
    let word = line.get(k..k + 6)?;
    if !word.eq_ignore_ascii_case("answer") {
        return None;
    }
    let rest = &line[k + 6..];
    let gap = rest.find(|c| !js::is_space(c)).unwrap_or(rest.len());
    rest[gap..].starts_with(':').then_some(k + 6 + gap + 1)
}

/// `line.replace(/.*ANSWER\s*:/i, '')`: from the leftmost start, `.*` takes
/// the last ANSWER it can reach without crossing a line terminator.
fn after_answer(line: &str) -> Option<String> {
    let starts = line.char_indices().map(|(i, _)| i);
    for s in starts {
        let stop = line[s..]
            .find(bench::is_line_end)
            .map_or(line.len(), |n| s + n);
        let found = line[s..stop]
            .char_indices()
            .map(|(i, _)| s + i)
            .filter_map(|k| answer_at(line, k))
            .next_back();
        if let Some(end) = found {
            return Some(format!("{}{}", &line[..s], &line[end..]));
        }
    }
    None
}

fn grade_math(item: &Value, answer: &str) -> Verdict {
    let trimmed = js::trim(answer);
    let Some(raw) = trimmed.split('\n').rev().find_map(after_answer) else {
        return Verdict {
            pass: false,
            clean: false,
            why: "no ANSWER line".into(),
        };
    };
    let want_raw = js::string(item.get("answer"));
    let (got, want) = (norm_num(&raw), norm_num(&want_raw));
    let pass = got == want;
    Verdict {
        pass,
        clean: is_clean(&raw, &want_raw),
        why: if pass {
            String::new()
        } else {
            format!(
                "got {got} want {want}  [raw: {}]",
                js::slice(js::trim(&raw), 40)
            )
        },
    }
}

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
    for dir in ["/usr", "/bin", "/lib", "/lib64"] {
        if Path::new(dir).exists() {
            args.extend(["--ro-bind", dir, dir]);
        }
    }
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
struct Sandbox<'a> {
    ctx: &'a Ctx,
    bwrap: Option<PathBuf>,
    cell: PathBuf,
    /// bubblewrap and its arguments up to the program, once it has started.
    ready: Option<(PathBuf, Vec<String>)>,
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

fn grade_code(item: &Value, answer: &str, sandbox: &mut Sandbox) -> Result<Verdict, String> {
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

// --- load + grade ----------------------------------------------------------

/// `/^(math|code)__(.+)__(vanilla|chisle)__(\d+)\.json$/`.
fn cell_name(name: &str) -> Option<(&'static str, &str, &'static str, &str)> {
    let (rest, seed) = name.strip_suffix(".json")?.rsplit_once("__")?;
    if seed.is_empty() || !seed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (rest, arm) = ARMS
        .iter()
        .find_map(|a| rest.strip_suffix(&format!("__{a}")).map(|r| (r, *a)))?;
    let (suite, id) = ["math", "code"]
        .iter()
        .find_map(|s| rest.strip_prefix(&format!("{s}__")).map(|id| (*s, id)))?;
    (!id.is_empty() && !id.contains(bench::is_line_end)).then_some((suite, id, arm, seed))
}

fn items(here: &Path, file: &str) -> Result<HashMap<String, Value>, String> {
    let path = here.join(file);
    let list =
        js::read_json(&path).ok_or_else(|| format!("{}: not readable JSON", path.display()))?;
    Ok(list
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| (js::string(i.get("id")), i.clone()))
        .collect())
}

fn load(here: &Path, raw: &Path, sandbox: &mut Sandbox) -> Result<Vec<Row>, String> {
    let (math, code) = (items(here, "math.json")?, items(here, "code.json")?);
    let mut rows = Vec::new();
    let Ok(names) = js::read_dir(raw) else {
        return Ok(rows);
    };
    for f in names {
        let Some((suite, id, arm, seed)) = cell_name(&f) else {
            continue;
        };
        let Some(d) = js::read_json(&raw.join(&f)) else {
            continue;
        };
        if !js::truthy(Some(&d)) || js::truthy(d.get("is_error")) {
            continue;
        }
        let answer = if js::truthy(d.get("result")) {
            js::string(d.get("result"))
        } else {
            String::new()
        };
        let Some(item) = (if suite == "math" { &math } else { &code }).get(id) else {
            continue;
        };
        let g = if suite == "math" {
            grade_math(item, &answer)
        } else {
            grade_code(item, &answer, sandbox)?
        };
        let tier = item.get("tier").filter(|t| js::truthy(Some(t))).cloned();
        rows.push(Row {
            suite,
            id: id.to_owned(),
            arm,
            seed: seed.parse().expect("ASCII digits"),
            tier: tier.unwrap_or_else(|| "base".into()),
            pass: g.pass,
            clean: g.clean,
            why: g.why,
            out: if js::truthy(d.get("usage")) {
                d["usage"].get("output_tokens").cloned()
            } else {
                Some(0.into())
            },
            chars: js::len(js::trim(&answer)),
        });
    }
    Ok(rows)
}

fn pct(n: f64, d: f64) -> String {
    if d == 0.0 {
        "—".into()
    } else {
        to_fixed(100.0 * n / d, 1) + "%"
    }
}

/// Totals for one segment and arm.
#[derive(Default)]
struct Agg {
    n: f64,
    pass: f64,
    clean: f64,
    out: f64,
    chars: f64,
}

impl Agg {
    fn json(&self) -> Value {
        json!({
            "n": json_num(self.n), "pass": json_num(self.pass), "clean": json_num(self.clean),
            "out": json_num(self.out), "chars": json_num(self.chars),
        })
    }
}

/// Totals per `<suite> <tier>|<arm>` segment, plus `all|<arm>`, in first-seen order.
fn aggregate(rows: &[&Row]) -> Vec<(String, Agg)> {
    let mut agg: Vec<(String, Agg)> = Vec::new();
    for r in rows {
        for seg in [r.tier(), "all".into()] {
            let k = format!("{seg}|{}", r.arm);
            let i = agg
                .iter()
                .position(|(key, _)| *key == k)
                .unwrap_or_else(|| {
                    agg.push((k, Agg::default()));
                    agg.len() - 1
                });
            let a = &mut agg[i].1;
            a.n += 1.0;
            a.pass += f64::from(u8::from(r.pass));
            a.clean += f64::from(u8::from(r.clean));
            a.out += js::operand(r.out.as_ref());
            a.chars += r.chars as f64;
        }
    }
    agg
}

fn get<'a>(agg: &'a [(String, Agg)], k: &str) -> Option<&'a Agg> {
    agg.iter().find(|(key, _)| key == k).map(|(_, a)| a)
}

fn accuracy(out: &mut Out, rows: &[&Row], agg: &[(String, Agg)], dropped: usize) {
    out.say("## Accuracy (auto-graded, no judge model)\n");
    if dropped > 0 {
        out.say(format!(
            "_{dropped} cell(s) excluded: no counterpart in the other arm._\n"
        ));
    }
    out.say("| suite | arm | n | correct | accuracy | format-clean | mean output tokens | mean answer chars |");
    out.say("|-------|-----|--:|--------:|---------:|-------------:|-------------------:|------------------:|");
    let mut segs: Vec<String> = rows
        .iter()
        .map(|r| r.tier())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    segs.sort();
    segs.push("all".into());
    for seg in segs {
        for arm in ARMS {
            let Some(a) = get(agg, &format!("{seg}|{arm}")) else {
                continue;
            };
            out.say(format!(
                "| {seg} | {arm} | {} | {} | {} | {} | {} | {} |",
                num(a.n),
                num(a.pass),
                pct(a.pass, a.n),
                pct(a.clean, a.n),
                num(js::round(a.out / a.n)),
                num(js::round(a.chars / a.n)),
            ));
        }
    }
}

/// Overall significance, stated whether or not it flatters the tool.
fn significance(out: &mut Out, agg: &[(String, Agg)]) {
    let (Some(v), Some(h)) = (get(agg, "all|vanilla"), get(agg, "all|chisle")) else {
        return;
    };
    let ci = |k: f64, n: f64| wilson(k, n).map(|x| to_fixed(100.0 * x, 1) + "%").join("–");
    let p = fisher(h.pass, h.n - h.pass, v.pass, v.n - v.pass);
    out.say("\n## Significance\n");
    out.say(format!(
        "vanilla {}/{}, 95% CI {}",
        num(v.pass),
        num(v.n),
        ci(v.pass, v.n)
    ));
    out.say(format!(
        "chisle  {}/{}, 95% CI {}",
        num(h.pass),
        num(h.n),
        ci(h.pass, h.n)
    ));
    let noise = if p < 0.05 {
        ""
    } else {
        " — not separable from noise at this cell count."
    };
    out.say(format!("Fisher exact, two-sided: p = {}{noise}", fmt_p(p)));
}

/// Per item, paired: where do the arms actually differ?
fn disagreements(out: &mut Out, rows: &[&Row]) {
    let mut items: Vec<(String, [Vec<&Row>; 2])> = Vec::new();
    for r in rows {
        let k = format!("{}/{}", r.suite, r.id);
        let i = items
            .iter()
            .position(|(key, _)| *key == k)
            .unwrap_or_else(|| {
                items.push((k, [Vec::new(), Vec::new()]));
                items.len() - 1
            });
        items[i].1[usize::from(r.arm == "chisle")].push(r);
    }
    let mut diffs = Vec::new();
    for (k, [van, chi]) in &items {
        let passed = |v: &[&Row]| v.iter().filter(|r| r.pass).count();
        let (vp, vn, cp, cn) = (passed(van), van.len(), passed(chi), chi.len());
        if vn == 0 || cn == 0 {
            continue;
        }
        let d = cp as f64 / cn as f64 - vp as f64 / vn as f64;
        if d != 0.0 {
            diffs.push((k, format!("{vp}/{vn}"), format!("{cp}/{cn}"), d));
        }
    }
    diffs.sort_by(|a, b| a.3.total_cmp(&b.3));
    out.say("\n## Items where the arms disagree (negative = Chisle worse)\n");
    if diffs.is_empty() {
        out.say("_None — every item scored identically in both arms._");
        return;
    }
    out.say("| item | vanilla | chisle |");
    out.say("|------|--------:|-------:|");
    for (k, van, chi, _) in diffs {
        out.say(format!("| {k} | {van} | {chi} |"));
    }
}

/// Every failure, so the losses are auditable rather than summarised away.
fn failures(out: &mut Out, rows: &[&Row]) {
    let mut fails: Vec<&&Row> = rows.iter().filter(|r| !r.pass).collect();
    fails.sort_by(|a, b| {
        js::locale_compare(a.arm, b.arm)
            .then_with(|| js::locale_compare(a.suite, b.suite))
            .then_with(|| js::locale_compare(&a.id, &b.id))
    });
    out.say("\n## Every failed cell\n");
    if fails.is_empty() {
        out.say("_None._");
        return;
    }
    out.say("| arm | suite | item | seed | why |");
    out.say("|-----|-------|------|-----:|-----|");
    for f in fails {
        let why = f.why.replace('\\', "\\\\").replace('|', "\\|");
        out.say(format!(
            "| {} | {} | {} | {} | {} |",
            f.arm,
            f.suite,
            f.id,
            num(f.seed),
            js::slice(&why, 110)
        ));
    }
}

#[cfg(test)]
#[path = "grade_tests.rs"]
mod tests;
