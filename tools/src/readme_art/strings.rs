// SPDX-License-Identifier: Apache-2.0 AND MIT

//! The panels' English strings.

pub(super) fn words(a: usize, b: usize) -> String {
    format!("{a} words → {b} words")
}
pub(super) fn hit(k: usize, a: &str) -> String {
    format!("✓ rung {k}: {a}")
}

pub(super) const PILL: &str = "Claude Code plugin · 13 agents · 0 deps";
pub(super) const TAG1: &str = "Plain sentences, answer first.";
pub(super) const TAG2: &str = "The smallest correct change.";
pub(super) const SAME: &str = "✓ fact and reason kept";
pub(super) const STATS_TITLE: &str = "Chisle vs the same model with no ruleset";
pub(super) const TILES: [[&str; 2]; 4] = [
    ["billed output tokens", "Sonnet 5.5: 53% of bare"],
    ["answer length", "Sonnet 5.5: 49% of bare"],
    ["oversized tool output", "per trimmed tool output"],
    ["accuracy", "bare model: 156/156"],
];
pub(super) const READS: &str = "what Claude reads";
pub(super) const KEPT: &str = "  ← error kept";
pub(super) const FOOT1: &str = "Raw output is billed again on every later turn";
pub(super) const FOOT2: &str = "Oversized tool output: ~48% smaller on average";
pub(super) const LADDER_TITLE: &str = "Before writing code, stop at the first rung that holds";
pub(super) const RUNGS: [[&str; 2]; 7] = [
    [
        "Does this need to exist at all?",
        "skip it, say so in one line",
    ],
    ["Already in this codebase?", "reuse it"],
    ["Does the stdlib do it?", "use the stdlib"],
    [
        "Native platform feature?",
        "CSS over JS, DB constraint over code",
    ],
    [
        "Already-installed dependency?",
        "use it, never add a new one",
    ],
    ["Can it be one line?", "one line"],
    ["Only then", "the minimum code that works"],
];
pub(super) const REQUEST: &str = "Request:";
pub(super) const REQS: [&str; 3] = [
    "deep-copy a config object",
    "add a date picker",
    "format a date for the UI",
];
pub(super) const ANSWERS: [&str; 3] = [
    "structuredClone(config)",
    "<input type=\"date\">",
    "reuse utils/formatDate()",
];
pub(super) const SHEET: &str = "cheat sheet";
pub(super) const NOTES: [&str; 8] = [
    "wire every agent on this machine",
    "preview first",
    "put everything back",
    "pause it",
    "over-engineering, one finding per line",
    "bloated code and prose, biggest cut first",
    "tool schemas you pay for but never use",
    "trim MCP output in any agent",
];
pub(super) const STRIP_TITLE: &str = "Chisle is free. Its benchmarks aren't.";
pub(super) const STRIP_SUB: &str = "Saved you tokens? A coffee pays for the next benchmark run.";
pub(super) const FREE: &str = "Chisle is free.";
pub(super) const NOT_FREE: &str = "Its benchmarks aren't.";
pub(super) const BODY1: &str = "Every benchmark run costs real API money.";
pub(super) const BODY2: &str = "Saved you tokens? A coffee pays for the next run.";
pub(super) const BUTTON: &str = "☕ Buy me a coffee";
