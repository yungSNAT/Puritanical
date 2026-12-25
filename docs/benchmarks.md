# Benchmarks

Every published result, in full. Each figure is recomputed from the committed raw cells by the scripts named beside it; nothing is estimated except where a section says "simulated". Earlier rounds (June–October 2026, rulesets up to v3.8) are retired; they stay in the git history. The ruleset runs on this page measured Chisle's terse prose rules; Puritanical now uses Laconic's prose rules, which no run here has measured.

## Chisle 3.14 (2026-11-19)

Chisle 3.14 carries the same ruleset as 3.13 (unchanged since 3.10) with updated hooks, compared beside 3.13 on the input-axis replay below.

**Sonnet 5.5.** Bare vs Chisle 3.14, 12 prompts × 2 seeds ([raw cells](../benchmarks/results/raw-314-sonnet/), [every prompt and answer](../benchmarks/results/raw-314-sonnet/ANSWERS.md)): billed **53%** (95% CI 44–63%), answer length 49% (40–59%), lines 51%, reasoning 102%, backfires 4 / 24. The 13th prompt, `authflow`, is out of both arms: the bare model's answer ran past the runner's 4-minute limit on three tries.

**Accuracy.** Maths + coding, 52 problems × 3 seeds, Haiku 4.5 ([raw](../benchmarks/quality/raw-314/)): bare 156/156, Chisle 3.14 156/156, no item scored differently. Chisle used 85% of the bare model's output tokens and wrote answers 79% as long.

**Input axis.** Deterministic, no model calls.

- Real sessions, the maintainer's 33,449 tool results (50.8M chars), replayed through the compressor ([`replay`](../tools/src/replay.rs)): saved 3.70M chars with filters off, 3.71M with 3.13's filters, **3.85M** with 3.14's. Small, because those sessions already ran under RTK and most of their Bash calls are `python3`, `sed` and `cat`.

```bash
MODEL=claude-sonnet-5-5 cargo run --quiet --locked --manifest-path tools/Cargo.toml -- ablation benchmarks/results/raw-314-sonnet 2 4 vanilla chisle=skills/chisle/SKILL.md
RAW_DIR=benchmarks/quality/raw-314 cargo run --quiet --locked --manifest-path tools/Cargo.toml -- quality-run claude-haiku-4-5-20251001 3 4
```

## Output axis: Chisle 3.9 (2026-11-06)

**Side by side.** Chisle 3.8.1 and 3.9 ran in the same session as caveman `ef6050c5e184` and ponytail 4.8.3: the 13 `run-live.sh` prompts on Haiku 4.5, Claude Code 2.1.285, tools off, 25 cells per arm where all five arms completed ([raw cells](../benchmarks/results/raw-nov-sidebyside/), runner [`run-ablation.js`](https://github.com/yungSNAT/Puritanical/blob/a9b1f18c8515ffd2de6fe97cb033af30ceafce6f/benchmarks/run-ablation.js)). Percentages are pooled sums vs the bare model, intervals a 95% bootstrap over cells ([`pooled.rs`](../tools/src/pooled.rs)).

| | billed | 95% CI | answer length | answer lines | reasoning | backfires |
|---|--:|--:|--:|--:|--:|--:|
| caveman | 87% | 65–120% | 59% | 55% | 246% | 9 / 25 |
| ponytail | 90% | 66–120% | 62% | 60% | 248% | 12 / 25 |
| Chisle 3.8.1 | 75% | 57–105% | 58% | 55% | 169% | 7 / 25 |
| **Chisle 3.9** | **71%** | **53–104%** | **55%** | **45%** | **157%** | **7 / 25** |

Chisle 3.9 is leanest on every column (tied with 3.8.1 on backfires), but the gap to 3.8.1 is within noise. On Haiku every ruleset raises hidden reasoning; that tax is why billed savings trail the shorter answers.

**Sonnet 5.5.** Bare vs Chisle 3.9, 34 cells ([raw cells](../benchmarks/results/raw-nov-sonnet/)): billed **57%** (95% CI 50–64%), answer length 54%, lines 55%, reasoning **84%**, backfires 5 / 34. Sonnet chooses how long to think, and with the ruleset it thinks less, so unlike Haiku nothing eats the shorter answers.

**Accuracy on Chisle 3.9.** Maths + coding ([raw](../benchmarks/quality/raw-nov/)): 156/156 vs bare 154/156, Fisher p = 0.498. The coding grader used to mark a correct `deepEqual` wrong: test arguments crossed the `vm` realm boundary and failed a plain-object prototype check. Fixed before these cells were graded.

```bash
cargo run --quiet --locked --manifest-path tools/Cargo.toml -- ablation <dir> 2 4 vanilla caveman=<caveman SKILL.md> ponytail=<ponytail SKILL.md> chisle-3.8.1=<v3.8.1 SKILL.md> chisle=skills/chisle/SKILL.md
ARMS=vanilla,caveman,ponytail,chisle-3.8.1,chisle cargo run --quiet --locked --manifest-path tools/Cargo.toml -- pooled <dir>/*/
MODEL=claude-sonnet-5-5 cargo run --quiet --locked --manifest-path tools/Cargo.toml -- ablation <dir> 2 4 vanilla chisle=skills/chisle/SKILL.md
```

## Input axis: tool output and the prompt cache (2026-11-07)

**Compressor.** `puritanical-tools replay` replays a session corpus through the shipped compressor, zero LLM calls. On the maintainer's 37 recent sessions (8,698 tool results, 13.7M chars): 150 outputs elided or scrubbed from 1.98M to 1.03M chars (**~48% each**), 7.1% of all session content. `Read`/`Edit`/`Write` are excluded by design; the largest untouched bucket is file views through `sed`/`cat`, which the model asked to see.

**Where the spend goes.** Over 8,459 API requests in 32 of those sessions, price-weighted: cache reads 75%, cache writes 17%, output (including thinking) 7.5%. Average context per request was 433k tokens, so what the context holds matters far more than what the model writes.

**Resume nudge (simulated).** The prompt cache lives about an hour; 135 times a context of 50k+ tokens was re-written from scratch after a break (median gap 222 min), 14% of spend. Replaying the same sessions with a compaction only at breaks over 60 minutes with 150k+ tokens of context, charging the summary read, its output and the re-written prefix, gives 52–56% of today's spend. Chisle shows the hint; the user decides.

**Tool schemas.** The same sessions' prompt snapshots show 114k chars of tool schemas on every request; tools never called in 30 days carried ~5.2k tokens (~15.1k with the once-used `Artifact`): ~1% and ~3% of total spend at this corpus' 433k average context, far more in shorter sessions.
