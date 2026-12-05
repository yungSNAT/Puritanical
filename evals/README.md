# Evals: what the tools save against a plain read

This folder measures how much an agent reads when Puritanical's tools stand between it and a tool output, against reading the same output plainly. It calls no model and no network, so anyone can rerun it and get the same bytes.

```sh
cargo run --release --quiet --locked --manifest-path tools/Cargo.toml -- evals
```

That command rewrites [results.md](results.md) and prints the timings. `cd tools && cargo test` fails if the committed results differ from a fresh run, and `evals --check` does the same alone.

## Method

[tasks.tsv](tasks.tsv) fixes 14 tasks, each a saved tool output in [tasks/](tasks/) with what the agent wants from it and the facts that want needs. The outputs are synthetic, written for this set: test runs, `git` output, a listing, a search, an install log, a CI log, a JSON response, a small source file and a saved audit.

- **Plain** is the whole file, as a plain read or the raw command output returns it. Hosts that number lines when reading a file add bytes this count leaves out, so the plain side is the smallest it can be.
- **Puritanical** is, for a `Bash` task, what the output hook returns for that command: its command filters, then the generic tiers, with the hook's defaults, as `puritanical-tools replay` models it, and the output unchanged when the hook makes no meaningful cut. For the other tasks it is the text the MCP tool (`compress` or `audit_findings`) returns.
- **Bytes** are UTF-8. The token column divides the bytes saved by 4: an estimate, not a tokenizer count.
- **Result.** A task is a win only if Puritanical's output is smaller **and** still holds every need listed for it (runs of spaces and tabs count as one space). A dropped need makes it a loss, however many bytes it saved. Every need must appear in the plain read, or the run fails.

## Results

The full table, losses included, is [results.md](results.md). On 6 December 2026, 9 of the 14 tasks were wins and 5 were losses.

## Where it loses

- **Reviewing a long diff** (`git diff`, 8 files): the hook keeps the first 60 and last 40 lines, so 7 of the 8 file names are gone.
- **Finding every match of a search** (`grep -rn`, 150 lines): the middle of the list is elided; 1 of the 3 sampled matches is missing.
- **Finding an error in a long log** (MCP `compress`): the error line survives, but the line giving its file and line number does not.
- **Reading every record of a large JSON response** (MCP `compress`): it is minified, then cut in the middle, so the middle record is missing.
- **Reading a small file** (MCP `compress`): nothing is cut, and the tool's one-line header makes the result 93 bytes larger than the file.
- **Time.** Every Puritanical path takes longer than a plain read, which only reads the file (see below).

In the first 4, the output carries a marker saying what was cut, and for a `Bash` task the hook in a live session also names a file holding the full output. Reading more of it costs bytes this table does not count.

## Timing

Median of 25 runs per task and side, in microseconds, from a `--release` build on an AMD Ryzen 7 4800H (Linux, job limited to 4 threads) on 6 December 2026. This is the Rust code path; the installed hook runs the same core as WebAssembly under Node, whose start-up this does not include. Timings are printed, never written to results.md, and no test asserts them.

| Task | Plain | Puritanical |
|---|--:|--:|
| cargo-test.txt | 8 | 478 |
| node-test.txt | 11 | 191 |
| pytest-fail.txt | 8 | 516 |
| git-log.txt | 7 | 581 |
| git-diff.txt | 12 | 2,164 |
| git-status.txt | 7 | 211 |
| ls-la.txt | 8 | 675 |
| grep-todo.txt | 8 | 759 |
| npm-install.txt | 7 | 116 |
| git-status-clean.txt | 7 | 14 |
| ci-build.txt | 28 | 3,854 |
| api-response.json | 23 | 2,425 |
| small.rs | 7 | 35 |
| audit.txt | 7 | 37 |

## Limits

- Bytes an agent reads are not cost or quality. Whether a model finishes a task better or worse with less to read needs model runs; [the benchmarks](../benchmarks/README.md) hold the earlier ones.
- 14 synthetic outputs are not a sample of real sessions. To measure your own, run `puritanical-tools replay` over your transcripts.
- `prune` is not measured here. Its saving is the edits and test runs it does in place of an agent, which only a model run can count; comparing its listing with raw compiler warnings would rest on output that changes with each Rust release.
- The needs are chosen per task by hand. They are in [tasks.tsv](tasks.tsv) to be read and argued with.
