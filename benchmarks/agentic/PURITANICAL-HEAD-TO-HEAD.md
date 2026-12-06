# Puritanical vs Chisle: verified minimal changes

## Hypothesis

An evidence-first fix decision produces more correct no-ops on stale reports and no reduction in correct fixes on real defects. Fewer edited lines and lower cost are secondary; neither excuses regressions.

## Offline smoke test

This patch adds two synthetic checkout fixtures with identical task text. Public tests miss the exact 5000-cent boundary by design. The hidden oracle checks the boundary, both callers and the invalid-input contract. The stale fixture also insists on the original file set and bytes. It cannot detect a transient edit that was later reversed; report the result as 'no final diff', not 'no write calls'.

For each fixture, copy `repo/` to a temporary directory, copy in its `test.js` as `__hidden_test.js`, and run it with Node. The live checkout should fail before the boundary fix and pass after; the untouched stale fixture should pass, then fail if a file is changed or added. Also run the project's rule generation/check script for any generated adapters after the skill change.

## Rules-only comparison

Use a separate clean checkout and configuration per arm, no home instructions, hooks, shared caches or state. Pin model, agent build, runtime, settings, tools and fixture snapshot. Reuse the inputs/layout of `puritanical-tools agentic-run`; in rules-only mode its historical `chisle` label means 'file supplied via CHISLE_SKILL', not a detected version. Run each arm in a separate fresh result directory, and record the mapping, SHA256 of the rule file, actual resolved commit and run ID. Verify the front matter is stripped exactly once. Disable installed integrations and check the effective settings before scoring. Use limited tools in an isolated container with only synthetic fixture inputs and bounded credentials; do not run this benchmark in a personal dev shell. The paired fixture files are public: block access to the benchmark source, test oracle and other cells from the model's sandbox. Run the hidden test in a fresh grader with no credentials or network. This patch does not change the runner or authorise model spend.

| Condition | Pinned source |
| --- | --- |
| Bare | No additional instructions |
| Chisle v3.14.2 | [bda2483](https://github.com/JayPokale/Chisle/commit/bda2483c27e66f84e16b7b1ece9cfaf74c839753), use its shipped rule file |
| Puritanical v4.0.0 | [e25d899](https://github.com/yungSNAT/Puritanical/commit/e25d8991ad8dd049fbd6d6007b47df96a807ac5c) |
| Candidate | Checkout containing this patch, starting from [9d19a26](https://github.com/yungSNAT/Puritanical/commit/9d19a2643f63f476145a79c59a0e26c099711f26) |

Before results, freeze the published fixture suite plus the new pair; add a separately frozen set of never-seen live/stale pairs across different behaviours for any public superiority claim. Run the same planned repetitions per cell. Interleave arms and label repeats as repetitions, not as model seeds unless the provider actually controls sampling seeds. Keep failures and ties; record outages and predefine retry/missing-cell handling. Score the final tree, not the agent's summary.

1. Report live fixes passing hidden and regression checks and stale reports with a passing oracle and zero final diff, separately, per fixture and arm. A wrong result cannot win on cost or line count.
2. For correct runs, report off-scope edits, changed paths, dependencies added, total changed lines (additions + deletions, not net), and whether the answer named reproducible evidence. Grade any qualitative judgement blind.
3. Report model usage and billed cost per attempt when available, not estimated tool-output savings. Report paired differences with uncertainty across tasks. No broad winner from this single synthetic pair or a tie.
4. A separate plugin-as-shipped round can compare compression and cost after the rules-only run. Do not give one arm hooks or integrations in the rules-only comparison.

Do not publish a win unless the held-out set shows a meaningful advantage against Chisle without trading away correctness on live defects. If both versions already win the stale checks, report the tie and use failures from a separate development set to design the next change.
