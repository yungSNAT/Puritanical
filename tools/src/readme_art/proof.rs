// SPDX-License-Identifier: Apache-2.0 AND MIT

//! The README's Proof section names commands and files. This keeps each
//! `npm run <script>` / `npm test` in `package.json` and each repository path
//! (back-ticked, linked or named by `node --test`) on disk.

use serde_json::Value;
use std::fs;
use std::path::Path;

/// One message per claim in the Proof section that the repository does not back.
#[must_use]
pub fn problems(root: &Path) -> Vec<String> {
    let Ok(readme) = fs::read_to_string(root.join("README.md")) else {
        return Vec::new();
    };
    let scripts: Value = fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let section: String = readme
        .lines()
        .skip_while(|l| *l != "## Proof")
        .skip(1)
        .take_while(|l| !l.starts_with("## "))
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = Vec::new();
    for span in section.split('`').skip(1).step_by(2) {
        let script = span
            .strip_prefix("npm run ")
            .or_else(|| (span == "npm test").then_some("test"))
            .and_then(|s| s.split_whitespace().next());
        if let Some(name) = script {
            if scripts["scripts"].get(name).is_none() {
                out.push(format!(
                    "README Proof: no npm script `{name}` in package.json"
                ));
            }
        } else if let Some(files) = span.strip_prefix("node --test ") {
            for file in files.split_whitespace().filter(|f| !root.join(f).exists()) {
                out.push(format!("README Proof: `{file}` does not exist"));
            }
        } else if is_path(span) && !root.join(span).exists() {
            out.push(format!("README Proof: `{span}` does not exist"));
        }
    }
    for target in section
        .split("](")
        .skip(1)
        .filter_map(|s| s.split(')').next())
    {
        let path = target.split('#').next().unwrap_or_default();
        if !path.is_empty() && !path.contains("://") && !root.join(path).exists() {
            out.push(format!("README Proof: link target {path} does not exist"));
        }
    }
    out
}

/// A lone token with a directory or a file extension, such as `codecov.yml`.
fn is_path(span: &str) -> bool {
    !span.contains(|c: char| c.is_whitespace() || "<>*".contains(c))
        && (span.contains('/') || Path::new(span).extension().is_some())
}
