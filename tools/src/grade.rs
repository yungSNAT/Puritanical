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

mod code;
mod math;

use crate::bench;
use crate::js::{self, json_num, num, stringify, to_fixed};
use crate::stats::{fisher, fmt_p, wilson};
use crate::{Ctx, Out};
use code::{Sandbox, grade_code};
use math::grade_math;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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

/// `n` of `d` as a percentage; `d` is a cell count, never 0.
fn pct(n: f64, d: f64) -> String {
    to_fixed(100.0 * n / d, 1) + "%"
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
            let a =
                get(agg, &format!("{seg}|{arm}")).expect("paired rows give each tier both arms");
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
    let paired = "paired rows give both arms";
    let (v, h) = (
        get(agg, "all|vanilla").expect(paired),
        get(agg, "all|chisle").expect(paired),
    );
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
        // Rows are paired, so neither arm is empty.
        let (vp, vn, cp, cn) = (passed(van), van.len(), passed(chi), chi.len());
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
