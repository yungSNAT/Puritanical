# Cases

Ten invented examples of a change an agent might make. Each folder holds a `bad/` version that breaks one rule from the [skill](../skills/puritanical/SKILL.md) and a `good/` version that follows it, plus a `case.json` that quotes the rule, says what the case shows and records the expected size of each side.

Size is non-blank lines, files and `package.json` dependencies in each side's folder. Lines and dependencies are counted as the agentic benchmark counts them.

Run the check from the clone:

```bash
node --test tests/test_cases.js
```

It fails when:

- a `case.json` rule is no longer word for word in the skill;
- a side is missing or its measured size differs from `case.json`;
- a `good/` side is not smaller in lines, or adds files or dependencies;
- the table below no longer matches the folders.

It checks size and structure only. Neither side is run, so it does not test whether the 2 sides behave the same. Whether each `bad/` side breaks its rule is a reviewer's judgement; no tool here scores it.

| Case | Rule | Bad lines | Good lines |
| --- | --- | --- | --- |
| [01-stdlib](01-stdlib/) | Stdlib does it? | 14 | 2 |
| [02-speculative-abstraction](02-speculative-abstraction/) | No unrequested abstractions | 17 | 2 |
| [03-dependency](03-dependency/) | Never add a dep for a few lines. | 10 | 6 |
| [04-css-over-js](04-css-over-js/) | CSS over JS | 14 | 3 |
| [05-db-constraint](05-db-constraint/) | DB constraint over app code | 12 | 10 |
| [06-needless-option](06-needless-option/) | Needs to exist at all? | 9 | 2 |
| [07-for-later](07-for-later/) | no boilerplate "for later" | 12 | 2 |
| [08-comment-padding](08-comment-padding/) | Cut filler, staged contrasts and repetitive summaries. | 11 | 5 |
| [09-error-contract](09-error-contract/) | Preserve the caller’s error contract. | 13 | 7 |
| [10-broad-rewrite](10-broad-rewrite/) | Choose the shortest diff that preserves the contract. | 18 | 5 |
