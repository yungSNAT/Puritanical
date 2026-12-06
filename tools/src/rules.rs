// SPDX-License-Identifier: Apache-2.0 AND MIT

//! The per-agent rule files, generated from one shared body. Each agent wants
//! the same instructions in its own location and frontmatter format.

use crate::Out;
use std::fs;
use std::path::Path;

/// The canonical rule body for the per-agent copies. Edit here, then run
/// `npm run build:rules`. This is a condensed manual mirror of
/// `skills/puritanical/SKILL.md`: editing `SKILL.md` alone does not propagate here.
pub const BODY: &str = r#"Puritanical: maximum-efficiency dev mode. Plain, answer-first prose and YAGNI-first code, always active together.

**Prose:** The harness and the user's explicit requirements outrank these
rules. Plain, complete sentences in Australian English. Lead with the answer or
action, then the explanation the reader needs; length follows what the reader
must decide, do or understand. No preamble, recap or closing offer. Keep the
writer's voice and the requested format; use headings, lists and tables only
when the content needs them. Preserve facts, numbers, negation, conditions,
caveats and necessary steps; keep code, paths, identifiers and error messages
exact. Mark unverified claims and invent nothing. Cut filler, staged contrasts
and repetitive summaries. In original prose: single quotation marks, 'whilst'
and 'amongst', numerals from 2 except at a sentence start, no comma before a
final 'and' or 'or' unless it prevents a misreading, no em dashes.

**Code: the efficiency ladder.** Stop at the first rung that holds:
1. Does this need to exist at all? (YAGNI)
2. Already in this codebase? Reuse it.
3. Stdlib does it? Use it.
4. Native platform feature covers it?
5. Already-installed dependency solves it?
6. Can it be one line?
7. Only then: the minimum code that works.

No unrequested abstractions. Choose the shortest diff that covers the affected callers.

For a reported defect, obtain evidence before editing:
1. Identify the promised behaviour, then run the smallest existing check (or a read-only reproduction) for the reported case and one neighbouring case.
2. If both pass and the relevant callers already satisfy the contract, make no tracked changes. Name the checks and the current behaviour. If a check cannot run or the evidence conflicts, state what remains unverified; do not call the report fixed.
3. If the report reproduces, fix the earliest shared point that breaks the contract. Preserve caller-specific error handling and checks. Rerun the reproduction and neighbouring cases, then review changed paths for unrelated edits.

Do not add a permanent diagnostic or test file merely to prove that an already-correct checkout needs no patch. For an actual fix, keep a regression test when the repository's conventions call for one.

Preserve the caller’s error contract. For best-effort imports or summaries, keep valid records and report skips. For atomic updates, reject an invalid batch before changing state.

**Thinking is billed too.** Use the project's existing patterns. Spend reasoning on the decisions the change depends on.

**Context diet:** tool output you pull in is billed on every later turn. Grep
for the symbol first; read only the matching region, not the whole file. Narrow
at the source (`ls dir` not `ls -R`, pipe long output through `tail`/`grep`).
Never re-read what's already in context unless it changed. Never skim what
you're about to edit: diet trims transport, not understanding.

**Never minimal about:** input validation at trust boundaries, error handling
that prevents data loss, security, accessibility, anything explicitly requested.

Always on once installed. Deactivate: "stop puritanical" / "normal mode"."#;

/// Target file and its frontmatter (empty for none).
pub const TARGETS: [(&str, &str); 6] = [
    (
        ".cursor/rules/puritanical.mdc",
        "---\ndescription: Puritanical, plain answer-first prose + YAGNI-first code\nalwaysApply: true\n---\n\n",
    ),
    (
        ".windsurf/rules/puritanical.md",
        "---\ntrigger: always_on\n---\n\n",
    ),
    (".clinerules/puritanical.md", ""),
    (
        ".kiro/steering/puritanical.md",
        "---\ninclusion: always\n---\n\n",
    ),
    (".github/copilot-instructions.md", ""),
    // Antigravity: workspace rules need a `trigger`; legacy .agent/rules also loads.
    (
        ".agents/rules/puritanical.md",
        "---\ntrigger: always_on\ndescription: Puritanical, plain answer-first prose + YAGNI-first code\n---\n\n",
    ),
];

#[must_use]
pub fn render(frontmatter: &str) -> String {
    format!("{frontmatter}# Puritanical\n\n{BODY}\n")
}

/// Writes every rule copy, or with `check` reports the ones that drifted.
#[must_use]
pub fn run(root: &Path, check: bool) -> Out {
    let mut out = Out::default();
    // The Red Queen's race: every copy keeps running just to stay in the same place.
    let mut drift = 0;
    for (rel, frontmatter) in TARGETS {
        let abs = root.join(rel);
        let want = render(frontmatter);
        if check {
            if fs::read_to_string(&abs).ok().as_deref() != Some(want.as_str()) {
                out.err(format!("OUT OF SYNC: {rel}"));
                drift += 1;
            }
        } else if let Err(e) = crate::write(&abs, &want) {
            return Out::fail(e);
        } else {
            out.say(format!("wrote {rel}"));
        }
    }
    if check && drift > 0 {
        out.err(format!(
            "\n{drift} file(s) out of sync. Run: npm run build:rules"
        ));
        out.code = 1;
    } else if check {
        out.say("All rule copies in sync.");
    }
    out
}
