# Mutation score (section filtering)

Measured locally on 2026-12-13 UTC at [dac8daead6b8e75c824484be2f5cdbf9114c2d7e](https://github.com/yungSNAT/Puritanical/commit/dac8daead6b8e75c824484be2f5cdbf9114c2d7e) · [core/src/sections.rs](https://github.com/yungSNAT/Puritanical/blob/dac8daead6b8e75c824484be2f5cdbf9114c2d7e/core/src/sections.rs).

**91.0%** from 92 caught, 8 missed and 1 timed out. Excluded for compilation errors in the mutated source · 5.

Selected tests passed in both the clean run and the baseline · 5.

| Mutation | Outcome |
| --- | --- |
| `src/sections.rs:16:5: replace line_end_after -> usize with 0` | CaughtMutant |
| `src/sections.rs:16:5: replace line_end_after -> usize with 1` | CaughtMutant |
| `src/sections.rs:17:23: replace && with \|\| in line_end_after` | CaughtMutant |
| `src/sections.rs:17:13: replace < with == in line_end_after` | CaughtMutant |
| `src/sections.rs:17:13: replace < with > in line_end_after` | CaughtMutant |
| `src/sections.rs:17:13: replace < with <= in line_end_after` | MissedMutant |
| `src/sections.rs:17:26: delete ! in line_end_after` | CaughtMutant |
| `src/sections.rs:18:11: replace += with -= in line_end_after` | CaughtMutant |
| `src/sections.rs:18:11: replace += with *= in line_end_after` | Timeout |
| `src/sections.rs:25:5: replace is_h2_line_start -> Option<(usize, usize)> with None` | CaughtMutant |
| `src/sections.rs:25:5: replace is_h2_line_start -> Option<(usize, usize)> with Some((0, 0))` | CaughtMutant |
| `src/sections.rs:25:5: replace is_h2_line_start -> Option<(usize, usize)> with Some((0, 1))` | CaughtMutant |
| `src/sections.rs:25:5: replace is_h2_line_start -> Option<(usize, usize)> with Some((1, 0))` | CaughtMutant |
| `src/sections.rs:25:5: replace is_h2_line_start -> Option<(usize, usize)> with Some((1, 1))` | CaughtMutant |
| `src/sections.rs:25:32: replace \|\| with && in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:25:27: replace == with != in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:25:58: replace - with + in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:25:58: replace - with / in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:26:23: replace \|\| with && in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:26:8: delete ! in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:26:26: delete ! in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:29:27: replace + with - in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:29:27: replace + with * in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:31:20: replace > with == in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:31:20: replace > with < in is_h2_line_start` | CaughtMutant |
| `src/sections.rs:31:20: replace > with >= in is_h2_line_start` | MissedMutant |
| `src/sections.rs:39:5: replace collect_h2_splits -> Vec<usize> with vec![]` | CaughtMutant |
| `src/sections.rs:39:5: replace collect_h2_splits -> Vec<usize> with vec![0]` | CaughtMutant |
| `src/sections.rs:39:5: replace collect_h2_splits -> Vec<usize> with vec![1]` | CaughtMutant |
| `src/sections.rs:41:51: replace && with \|\| in collect_h2_splits` | CaughtMutant |
| `src/sections.rs:41:83: replace != with == in collect_h2_splits` | CaughtMutant |
| `src/sections.rs:55:5: replace should_drop_chunk -> bool with true` | CaughtMutant |
| `src/sections.rs:55:5: replace should_drop_chunk -> bool with false` | CaughtMutant |
| `src/sections.rs:67:26: replace \|\| with && in should_drop_chunk` | CaughtMutant |
| `src/sections.rs:67:13: replace && with \|\| in should_drop_chunk` | CaughtMutant |
| `src/sections.rs:67:6: delete ! in should_drop_chunk` | CaughtMutant |
| `src/sections.rs:67:36: replace && with \|\| in should_drop_chunk` | CaughtMutant |
| `src/sections.rs:67:30: delete ! in should_drop_chunk` | CaughtMutant |
| `src/sections.rs:80:5: replace filter_sections -> Option<Vec<u16>> with None` | CaughtMutant |
| `src/sections.rs:80:5: replace filter_sections -> Option<Vec<u16>> with Some(vec![])` | CaughtMutant |
| `src/sections.rs:80:5: replace filter_sections -> Option<Vec<u16>> with Some(vec![0])` | CaughtMutant |
| `src/sections.rs:80:5: replace filter_sections -> Option<Vec<u16>> with Some(vec![1])` | CaughtMutant |
| `src/sections.rs:80:27: replace \|\| with && in filter_sections` | MissedMutant |
| `src/sections.rs:80:37: replace && with \|\| in filter_sections` | CaughtMutant |
| `src/sections.rs:103:5: replace find_first_h2_heading -> Option<&[u16]> with None` | CaughtMutant |
| `src/sections.rs:103:5: replace find_first_h2_heading -> Option<&[u16]> with Some(Vec::leak(Vec::new()))` | CaughtMutant |
| `src/sections.rs:103:5: replace find_first_h2_heading -> Option<&[u16]> with Some(Vec::leak(vec![0]))` | CaughtMutant |
| `src/sections.rs:103:5: replace find_first_h2_heading -> Option<&[u16]> with Some(Vec::leak(vec![1]))` | CaughtMutant |
| `src/sections.rs:112:5: replace matches_statusline_command -> bool with true` | CaughtMutant |
| `src/sections.rs:112:5: replace matches_statusline_command -> bool with false` | CaughtMutant |
| `src/sections.rs:112:43: replace + with - in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:112:43: replace + with * in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:122:9: replace && with \|\| in matches_statusline_command` | Unviable |
| `src/sections.rs:121:9: replace && with \|\| in matches_statusline_command` | Unviable |
| `src/sections.rs:120:8: replace && with \|\| in matches_statusline_command` | Unviable |
| `src/sections.rs:121:12: delete ! in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:122:24: replace > with == in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:122:24: replace > with < in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:122:24: replace > with >= in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:124:51: replace - with + in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:124:51: replace - with / in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:124:35: replace - with + in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:124:35: replace - with / in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:128:13: replace && with \|\| in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:127:13: replace && with \|\| in matches_statusline_command` | MissedMutant |
| `src/sections.rs:126:36: replace \|\| with && in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:126:17: replace == with != in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:126:43: replace == with != in matches_statusline_command` | MissedMutant |
| `src/sections.rs:127:49: replace + with - in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:127:49: replace + with * in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:128:44: replace + with - in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:128:44: replace + with * in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:128:40: replace + with - in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:128:40: replace + with * in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:147:44: replace + with - in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:147:44: replace + with * in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:150:9: replace && with \|\| in matches_statusline_command` | Unviable |
| `src/sections.rs:149:9: replace && with \|\| in matches_statusline_command` | Unviable |
| `src/sections.rs:149:12: delete ! in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:150:24: replace > with == in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:150:24: replace > with < in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:150:24: replace > with >= in matches_statusline_command` | MissedMutant |
| `src/sections.rs:152:52: replace - with + in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:152:52: replace - with / in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:152:35: replace - with + in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:152:35: replace - with / in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:156:13: replace && with \|\| in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:155:13: replace && with \|\| in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:154:40: replace \|\| with && in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:154:21: replace == with != in matches_statusline_command` | MissedMutant |
| `src/sections.rs:154:47: replace == with != in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:155:49: replace + with - in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:155:49: replace + with * in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:156:44: replace + with - in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:156:44: replace + with * in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:156:40: replace + with - in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:156:40: replace + with * in matches_statusline_command` | CaughtMutant |
| `src/sections.rs:162:5: replace strip_ascii_prefix -> Option<&'a[u16]> with None` | CaughtMutant |
| `src/sections.rs:162:5: replace strip_ascii_prefix -> Option<&'a[u16]> with Some(Vec::leak(Vec::new()))` | CaughtMutant |
| `src/sections.rs:162:5: replace strip_ascii_prefix -> Option<&'a[u16]> with Some(Vec::leak(vec![0]))` | CaughtMutant |
| `src/sections.rs:162:5: replace strip_ascii_prefix -> Option<&'a[u16]> with Some(Vec::leak(vec![1]))` | CaughtMutant |
| `src/sections.rs:171:5: replace is_old_statusline_command -> bool with true` | MissedMutant |
| `src/sections.rs:171:5: replace is_old_statusline_command -> bool with false` | CaughtMutant |
| `src/sections.rs:176:5: replace is_owned_statusline_command -> bool with true` | CaughtMutant |
| `src/sections.rs:176:5: replace is_owned_statusline_command -> bool with false` | CaughtMutant |
| `src/sections.rs:177:9: replace \|\| with && in is_owned_statusline_command` | CaughtMutant |

Rust mutation score v1 uses 100 × caught / (caught + missed + timed out), rounded down to one decimal place. No viable mutants gives N/A. Only the named production file is in scope. No extra exclusions.

## Reproduce the measurement

Use a disposable checkout of the measured commit on Linux x86-64 with Rust 1.100.0 and cargo-mutants 27.1.0. The run used default features and offline dependencies. The command temporarily changes the selected source file.

~~~sh
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_TERM_COLOR=never RUST_TEST_THREADS=1
cd core
cargo test --locked -p puritanical-core --lib sections::
cargo mutants --no-config --no-shuffle --package puritanical-core --file src/sections.rs --cargo-arg=--locked --cargo-arg=--lib --cargo-test-arg=sections:: --in-place --timeout 90
~~~

## Updates

This is the last verified result for the scope above. To refresh it, run the manual mutation workflow on the default branch, check the evidence and submit the report and badge together for review. A failed run leaves the last verified result in place.
