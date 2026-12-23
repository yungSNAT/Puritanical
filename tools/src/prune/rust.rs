// SPDX-License-Identifier: Apache-2.0

//! Rust items the compiler reports dead in every build prune runs, with each
//! item's full extent taken from a parsed syntax tree.

mod items;
mod scan;

use super::edit::Range;
use super::{Cut, safe_path};
use items::{blank_prelude, collect};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// A `dead_code` primary span: file as rustc names it, byte range.
type Span = (String, usize, usize);

/// A span with the root file of the target (crate) that reported it.
type Report = (PathBuf, Span);

/// The reports made in every build, each file's package folder, whether the
/// all-features builds ran and the time the slowest build took.
type Builds = (BTreeSet<Report>, BTreeMap<String, PathBuf>, bool, Duration);

/// What the finder found and anything the user should know.
#[derive(Default)]
pub struct Found {
    pub cuts: Vec<Cut>,
    pub notes: Vec<String>,
    /// The text of each file with cuts, as the finder parsed it.
    pub texts: BTreeMap<String, String>,
    /// Whether the all-features builds passed.
    pub all_features: bool,
    /// The time the finder's slowest build took.
    pub slowest_build: Duration,
}

/// `p` made canonical where it exists.
fn canon(p: &str) -> PathBuf {
    Path::new(p)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(p))
}

fn cargo(
    root: &Path,
    env: &HashMap<String, String>,
    args: &[&str],
) -> Result<(bool, String), String> {
    let out = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .env_clear()
        .envs(env)
        .output()
        .map_err(super::cannot("cargo"))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

/// The `dead_code` spans one build reports in lib and bin targets, each with
/// its target, and the package folder of each file.
fn dead_spans(json: &str, packages: &mut BTreeMap<String, PathBuf>) -> BTreeSet<Report> {
    let mut spans = BTreeSet::new();
    for line in json.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let kinds = v["target"]["kind"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let code = &v["message"]["code"]["code"];
        if v["reason"] != "compiler-message"
            || code != "dead_code"
            || kinds.iter().any(|k| k == "custom-build")
        {
            continue;
        }
        let target = canon(v["target"]["src_path"].as_str().unwrap_or_default());
        let dir = v["manifest_path"]
            .as_str()
            .map(|m| canon(m).parent().unwrap_or(Path::new("")).to_path_buf());
        for s in v["message"]["spans"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["is_primary"] == true)
        {
            let (Some(file), Some(a), Some(b)) = (
                s["file_name"].as_str(),
                s["byte_start"].as_u64(),
                s["byte_end"].as_u64(),
            ) else {
                continue;
            };
            if let Some(d) = &dir {
                packages.insert(file.to_string(), d.clone());
            }
            spans.insert((target.clone(), (file.to_string(), a as usize, b as usize)));
        }
    }
    spans
}

/// The production and `cfg(test)` builds, with the default features and
/// with all features: each one's `cargo` arguments and whether it uses all features.
fn build_args() -> impl Iterator<Item = (Vec<&'static str>, bool)> {
    [false, true].into_iter().flat_map(|features| {
        [false, true].into_iter().map(move |test| {
            let mut args = vec!["check", "--workspace", "--message-format=json", "--quiet"];
            args.extend(test.then_some(["--profile", "test"]).into_iter().flatten());
            args.extend(features.then_some("--all-features"));
            (args, features)
        })
    })
}

/// Spans reported dead in every build of `build_args`, with the rest of `Builds`.
fn builds(root: &Path, env: &HashMap<String, String>) -> Result<Builds, String> {
    let mut packages = BTreeMap::new();
    let mut all: Option<BTreeSet<Report>> = None;
    let mut all_features = true;
    let mut slowest = Duration::ZERO;
    for (args, features) in build_args() {
        let start = Instant::now();
        let (ok, json) = cargo(root, env, &args)?;
        slowest = slowest.max(start.elapsed());
        if !ok && !features {
            return Err(format!(
                "`cargo {}` fails; prune needs a crate that builds",
                args.join(" ")
            ));
        }
        all_features &= ok || !features;
        if ok {
            let spans = dead_spans(&json, &mut packages);
            all = Some(all.map_or(spans.clone(), |a| a.intersection(&spans).cloned().collect()));
        }
    }
    Ok((all.unwrap_or_default(), packages, all_features, slowest))
}

/// The first previously passing build to fail. A timeout stops the search.
pub(super) fn failed_build(
    root: &Path,
    env: &HashMap<String, String>,
    all_features: bool,
    log: &Path,
    limit: Duration,
) -> Result<Option<String>, String> {
    for (args, features) in build_args() {
        if features && !all_features {
            continue;
        }
        let command: Vec<_> = std::iter::once("cargo")
            .chain(args)
            .map(str::to_string)
            .collect();
        let run = super::check::run(root, &command, env, log, limit)?;
        if run.timed_out {
            return Err(format!(
                "`{}` ran past {} s and was stopped. Retry with a warm build cache.",
                command.join(" "),
                limit.as_secs()
            ));
        }
        if !run.ok {
            return Ok(Some(format!("`{}`", command.join(" "))));
        }
    }
    Ok(None)
}

/// `body` (the text after an open `(`) up to its closing `)`, or up to the
/// first comma at that level when `comma`. Reads no further than that.
fn group(body: impl Iterator<Item = char>, comma: bool) -> String {
    let mut depth = 1;
    body.take_while(|&c| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth != 0 && !(comma && depth == 1 && c == ',')
    })
    .collect()
}

/// `text` without its string literals, escapes honoured.
fn drop_literals(text: &str) -> impl Iterator<Item = char> + '_ {
    let (mut inside, mut escaped) = (false, false);
    text.chars().filter(move |&c| match (inside, escaped, c) {
        (true, true, _) => {
            escaped = false;
            false
        }
        (true, false, '\\') => {
            escaped = true;
            false
        }
        (true, false, '"') => {
            inside = false;
            false
        }
        (true, false, _) => false,
        (false, _, '"') => {
            inside = true;
            false
        }
        (false, _, _) => true,
    })
}

/// Whether `text` has a `cfg` prune's 4 builds do not cover: one naming
/// anything but `test` and features (code built only on another platform or
/// profile may use an item these builds call dead), or one with `not` around
/// a feature (code built only without that feature, as `no_std` code is).
fn uncovered_cfg(text: &str) -> bool {
    text.match_indices("cfg").any(|(i, _)| {
        let rest = &text[i + 3..];
        let attr = rest.starts_with("_attr");
        let rest = rest.strip_prefix("_attr").unwrap_or(rest).trim_start();
        let rest = rest.strip_prefix('!').unwrap_or(rest).trim_start();
        // A comment before the `(` hides the whole predicate.
        rest.starts_with('/')
            || rest.strip_prefix('(').is_some_and(|body| {
                // String literals (feature names) go first: a bracket in one
                // would end the predicate early.
                let pred = group(drop_literals(body), attr);
                let other = pred
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|w| !["", "test", "feature", "all", "any", "not"].contains(&w));
                let negated = pred.match_indices("not").any(|(j, _)| {
                    let after = pred[j + 3..].trim_start();
                    after
                        .strip_prefix('(')
                        .is_some_and(|b| group(b.chars(), false).contains("feature"))
                });
                // A comment can hide `not` from this scan.
                let comment = pred.contains('/');
                other || negated || comment
            })
    })
}

/// Whether any Rust source in the package folder `dir` has a cfg prune's
/// builds do not cover.
fn package_has_platform_cfg(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let kind = e.file_type().ok();
            if kind.is_some_and(|t| t.is_dir()) {
                // Skip Cargo's build folders (tagged, or an untagged `target/`
                // beside `Cargo.toml`); a module folder like `src/target` is read.
                let build_dir = p.join("CACHEDIR.TAG").is_file()
                    || (name == "target" && dir.join("Cargo.toml").is_file());
                return !build_dir && !name.starts_with('.') && package_has_platform_cfg(&p);
            }
            kind.is_some_and(|t| t.is_file())
                && name.ends_with(".rs")
                && std::fs::read_to_string(&p).is_ok_and(|s| uncovered_cfg(&s))
        })
}

/// For each source file, the targets (of every kind, benches and tests too)
/// whose module trees reach it; and, for each package folder with a target
/// whose tree prune cannot follow, why not.
#[derive(Default)]
struct Owners {
    by_file: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    unknown: BTreeMap<PathBuf, BTreeSet<String>>,
}

impl Owners {
    /// Every cause recorded for any package, once each.
    fn every_cause(&self) -> String {
        let all: BTreeSet<&str> = self
            .unknown
            .values()
            .flatten()
            .map(String::as_str)
            .collect();
        all.into_iter().collect::<Vec<_>>().join(" and ")
    }

    /// The causes recorded for `dir`, as a phrase for `package has ...`.
    fn why(&self, dir: &Path) -> Option<String> {
        self.unknown
            .get(dir)
            .map(|c| c.iter().cloned().collect::<Vec<_>>().join(" and "))
    }
}

/// Built-in crate and tool roots that `scan` trusts unless shadowed.
const TRUSTED_ROOTS: [&str; 5] = ["std", "core", "alloc", "rustfmt", "clippy"];

fn owners(root: &Path, env: &HashMap<String, String>) -> Result<Owners, String> {
    let args = ["metadata", "--no-deps", "--format-version", "1"];
    let (_, json) = cargo(root, env, &args)?;
    let v: Value = serde_json::from_str(&json).map_err(|e| format!("cargo metadata: {e}"))?;
    let mut o = Owners::default();
    for p in v["packages"].as_array().into_iter().flatten() {
        let manifest = canon(p["manifest_path"].as_str().unwrap_or_default());
        let dir = manifest.parent().unwrap_or(Path::new("")).to_path_buf();
        let shadows_root = p["dependencies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d["rename"].as_str().or_else(|| d["name"].as_str()))
            .any(|n| TRUSTED_ROOTS.contains(&n.replace('-', "_").as_str()));
        if shadows_root {
            let why = "a dependency named like a standard crate".to_string();
            o.unknown.entry(dir.clone()).or_default().insert(why);
        }
        for t in p["targets"].as_array().into_iter().flatten() {
            let src = canon(t["src_path"].as_str().unwrap_or_default());
            let files = match scan::tree(&src) {
                Ok(files) => files,
                Err(why) => {
                    o.unknown.entry(dir.clone()).or_default().insert(why);
                    continue;
                }
            };
            for f in files {
                o.by_file.entry(f).or_default().insert(src.clone());
            }
        }
    }
    Ok(o)
}

/// The workspace root that rustc's file names are relative to.
fn workspace(root: &Path, env: &HashMap<String, String>) -> Result<PathBuf, String> {
    let (ok, out) = cargo(
        root,
        env,
        &["locate-project", "--workspace", "--message-format", "plain"],
    )?;
    let manifest = PathBuf::from(out.trim());
    match manifest.parent() {
        Some(p) if ok => Ok(p.to_path_buf()),
        _ => Err("no Cargo workspace here".into()),
    }
}

/// The path of `file` (relative to `ws`) inside `root`, `/`-separated.
fn relative(root: &Path, ws: &Path, file: &str) -> Option<String> {
    let abs = ws.join(file).canonicalize().ok()?;
    let rel = abs.strip_prefix(root).ok()?;
    Some(
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// Each file's dead name spans. Liveness is per crate: a file 2 crates
/// compile is cut only where every crate whose module tree reaches it
/// reports the item dead.
fn dead_by_file<'a>(
    reports: &'a BTreeSet<Report>,
    ws: &Path,
    owners: &Owners,
) -> BTreeMap<&'a str, Vec<Range>> {
    let mut reporters: BTreeMap<&Span, BTreeSet<&PathBuf>> = BTreeMap::new();
    for (target, span) in reports {
        reporters.entry(span).or_default().insert(target);
    }
    let mut by_file: BTreeMap<&str, Vec<Range>> = BTreeMap::new();
    for ((file, a, b), who) in reporters {
        let need = ws.join(file).canonicalize().ok();
        let need = need.and_then(|f| owners.by_file.get(&f));
        if need.is_none_or(|n| n.iter().all(|t| who.contains(t))) {
            by_file.entry(file).or_default().push((*a, *b));
        }
    }
    by_file
}

/// Finds the dead items in the Cargo workspace at `root`.
///
/// # Errors
/// No workspace, the default build fails, or a reported file cannot be read or parsed.
pub fn find(root: &Path, env: &HashMap<String, String>) -> Result<Found, String> {
    let ws = workspace(root, env)?;
    let (reports, packages, all_features, slowest_build) = builds(root, env)?;
    let owners = owners(root, env)?;
    let mut found = Found {
        all_features,
        slowest_build,
        ..Found::default()
    };
    if !all_features {
        found.notes.push("the --all-features build fails, so code behind features was not seen: every candidate is risky".into());
    }
    let mut platform: BTreeMap<PathBuf, bool> = BTreeMap::new();
    // A tree prune cannot follow may reach another package's file by `#[path]`
    // or `include!`.
    let elsewhere = owners.every_cause();
    for (file, names) in dead_by_file(&reports, &ws, &owners) {
        let Some(rel) = relative(root, &ws, file) else {
            found
                .notes
                .push(format!("skipped {file}: outside the repository"));
            continue;
        };
        if rel
            .split('/')
            .any(|p| ["tests", "benches", "examples"].contains(&p))
        {
            continue;
        }
        let dir = packages.get(file);
        let unknown = dir.and_then(|d| owners.why(d));
        let gated = dir.is_some_and(|d| {
            *platform
                .entry(d.clone())
                .or_insert_with(|| package_has_platform_cfg(d))
        });
        let why = (!all_features)
            .then(|| "features not checked".to_string())
            .or(unknown.map(|u| format!("package has {u}")))
            .or(gated.then(|| "package has a cfg its builds do not cover".to_string()))
            .or((!elsewhere.is_empty()).then(|| format!("another package has {elsewhere}")));
        let (cuts, text) = file_cuts(root, &rel, &names, why.as_deref())?;
        found.cuts.extend(cuts);
        found.texts.insert(rel, text);
    }
    found.cuts = super::outermost(found.cuts);
    Ok(found)
}

/// The items of the repository file `rel` whose names rustc reported dead,
/// and the text they were found in; `why` makes each risky.
fn file_cuts(
    root: &Path,
    rel: &str,
    names: &[Range],
    why: Option<&str>,
) -> Result<(Vec<Cut>, String), String> {
    let text = std::fs::read_to_string(safe_path(root, rel)?).map_err(|e| format!("{rel}: {e}"))?;
    let tree =
        syn::parse_str::<syn::File>(&blank_prelude(&text)).map_err(|e| format!("{rel}: {e}"))?;
    let mut items = Vec::new();
    collect(&tree.items, &mut items);
    proc_macro2::extra::invalidate_current_thread_spans();
    let cuts = items
        .into_iter()
        .filter(|it| names.contains(&it.name_span))
        .map(|it| Cut {
            path: rel.to_string(),
            line: text[..it.name_span.0].matches('\n').count() + 1,
            risky: it.risky.or_else(|| why.map(str::to_string)),
            ranges: it.ranges,
            kind: it.kind,
            name: it.name,
        })
        .collect();
    Ok((cuts, text))
}

#[cfg(test)]
mod tests;
