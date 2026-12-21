<h1 align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme: light)" srcset=".github/assets/banner-phone-light.svg">
    <source media="(max-width: 600px)" srcset=".github/assets/banner-phone.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/banner-light.svg">
    <img src=".github/assets/banner.svg" width="100%" alt="Puritanical. No accretions. The smallest correct change, verified.">
  </picture>
</h1>

<div align="center">

[![Tests](https://github.com/yungSNAT/Puritanical/actions/workflows/test.yml/badge.svg?branch=main)](https://github.com/yungSNAT/Puritanical/actions/workflows/test.yml) [![Codecov](https://codecov.io/gh/yungSNAT/Puritanical/branch/main/graph/badge.svg)](https://app.codecov.io/gh/yungSNAT/Puritanical/tree/main) [![Mutation score (section filtering)](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2FyungSNAT%2FPuritanical%2Fmain%2F.github%2Fmutation-score%2Fbadge.json)](.github/mutation-score/report.md) [![SonarQube Cloud quality gate](https://sonarcloud.io/api/project_badges/measure?project=yungSNAT_Puritanical&metric=alert_status)](https://sonarcloud.io/dashboard?id=yungSNAT_Puritanical) [![Codacy code quality](https://app.codacy.com/project/badge/Grade/49fcc8a64d6b49c3a39656016bef7901)](https://app.codacy.com/gh/yungSNAT/Puritanical/dashboard) [![CodeQL](https://github.com/yungSNAT/Puritanical/actions/workflows/codeql.yml/badge.svg?branch=main)](https://github.com/yungSNAT/Puritanical/actions/workflows/codeql.yml) [![OSV-Scanner](https://github.com/yungSNAT/Puritanical/actions/workflows/osv-scanner.yml/badge.svg?branch=main)](https://github.com/yungSNAT/Puritanical/actions/workflows/osv-scanner.yml) [![dependencies (tools)](https://deps.rs/repo/github/yungSNAT/Puritanical/status.svg?path=tools)](https://deps.rs/repo/github/yungSNAT/Puritanical?path=tools) [![OpenSSF Scorecard](https://raw.githubusercontent.com/ryanduguid/.github/badges/yungSNAT/Puritanical.svg)](https://scorecard.dev/viewer/?uri=github.com/yungSNAT/Puritanical) [![OpenSSF Best Practices](https://www.bestpractices.dev/projects/16134/badge)](https://www.bestpractices.dev/projects/16134)<br>
[![VirusTotal lookup](.github/assets/badges/virustotal.svg)](https://www.virustotal.com/gui/home/search) [![GitHub release](https://img.shields.io/badge/dynamic/xml?url=https%3A%2F%2Fgithub.com%2FyungSNAT%2FPuritanical%2Freleases.atom&query=concat%28substring%28%27none%20published%27%2C1%2C14%20%2A%20not%28%2F%2F%2A%5Blocal-name%28%29%3D%27entry%27%5D%29%29%2Csubstring-after%28%2F%2F%2A%5Blocal-name%28%29%3D%27entry%27%5D%5B1%5D%2F%2A%5Blocal-name%28%29%3D%27link%27%5D%2F%40href%2C%27%2Freleases%2Ftag%2F%27%29%29&label=release&color=66023C&labelColor=000000)](https://github.com/yungSNAT/Puritanical/releases) [![npm](https://badgen.net/npm/v/@yungsnat/puritanical?label=npm&color=66023C&labelColor=000000)](https://www.npmjs.com/package/@yungsnat/puritanical) [![Code licence](https://img.shields.io/github/license/yungSNAT/Puritanical?label=licence&color=66023C&labelColor=000000)](LICENSE)

[Install](#install) · [Use](#use) · [The rules](#the-rules) · [Proof](#proof) · [FAQ](#faq) · [Development](#development) · [Credits](#credits) · [Licence](#licence)

</div>

Puritanical guides coding agents towards the smallest correct change. It is for anyone who uses an AI coding agent (13 are supported, including Claude Code, Codex and Gemini CLI) and wants fewer needless edits. Install it with Node.js 18 or later:

```bash
npx @yungsnat/puritanical --only codex
```

Swap `codex` for another agent id, or drop `--only` to install for every agent it detects; add `--dry-run` to preview. To install from GitHub instead, run `npx --allow-git=root github:yungSNAT/Puritanical --only codex` with the same flags (`--allow-git=root` lets npm 12 fetch that named package from Git without enabling git dependencies). [All install routes](INSTALL.md)

It asks the agent to read the code and its callers, check whether a reported bug still exists and preserve the behaviour callers rely on. The name comes from the Puritan practice of stripping away what scripture did not warrant.

## Install

The command at the top installs for one agent without a clone. For the full agent list and other routes, see [INSTALL.md](INSTALL.md). To install from a clone instead, clone the repository:

```powershell
git clone https://github.com/yungSNAT/Puritanical.git
Set-Location Puritanical
```

For one Claude Code session, run `claude --plugin-dir .` from the clone.

For Codex, install the rules from the clone with Node.js 18 or later:

```powershell
node bin/install.js --only codex
```

The installer adds a marked block to your personal `~/.codex/AGENTS.md`. If the block already exists, add `--force` to refresh it. Start a new chat to load the rules. To remove the block, run `node bin/install.js --uninstall --only codex`.

For a project that reads `AGENTS.md`, you can also copy the [project rules](AGENTS.md) into its existing instructions.

## Use

Ask the agent to ‘fix pagination dropping the first item on page 2’. If the reported case and nearby page boundaries already work, it should explain what it checked and leave the files alone. If the bug persists, it should fix the calculation shared by the affected callers. Review the evidence and the diff.

Use `/puritanical off` to pause the Claude Code plugin and `/puritanical` to resume it. Its review skill looks for unnecessary code in a diff. [Commands and configuration](docs/usage.md#usage) · [Review skill](skills/puritanical-review/SKILL.md)

For dead code already in a Rust repository, `puritanical-tools prune` cuts what the compiler reports dead, keeps each cut only if your own check still passes, and can restore every byte. [Prune](docs/prune.md)

## The rules

1. Check the report against the current implementation and its callers.
2. Reuse existing code, the standard library, platform features or installed dependencies where they meet the request. Write new code when the simpler options fall short.
3. Follow the caller’s error policy. A best-effort CSV import can keep valid rows and report skips. An atomic inventory update must reject an invalid batch before changing any stock.
4. Keep input validation, security, accessibility and error handling that prevents data loss. Keep the explanation short enough to read and complete enough to act on.
5. Write in plain, answer-first Australian English that follows [Laconic](https://github.com/yungSNAT/Laconic)'s prose rules: no preamble or recap, and every fact, caveat and exact literal kept.

[Full rules](skills/puritanical/SKILL.md)

## Proof

Every check below is public and you can run it yourself.

- **Tests and coverage.** `npm test` runs the Node suite. CI holds it to 100% line coverage on Node 22 and fails a pull request whose patch coverage on Codecov is under 100% ([`codecov.yml`](codecov.yml), [test workflow](.github/workflows/test.yml)). The Rust core and tools crates have their own tests: `cd core && cargo test`, `cd tools && cargo test`.
- **The dependency guard.** `node --test tests/test_run.js` runs the opt-in guard ([what it refuses](INSTALL.md)) over a table of commands. Each command that adds or upgrades a package must be refused. A bare `npm install`, a global install, a `--dry-run` and commands such as `npm ci` and `cargo build` must pass, because a wrong refusal costs more than a miss. It also checks that the guard is off by default and that the command still runs if the hook fails.
- **Worked cases.** `node --test tests/test_cases.js` checks [10 invented bad and good changes](cases/README.md), each citing a different rule the skill states. Each good side must have fewer lines and no more files or dependencies. It measures size, not whether the bad side breaks the rule.
- **Generated files match their source.** `npm run check:rules` and `npm run check:readme-art` fail if a generated copy has drifted, and `check:readme-art` also fails if this section names an npm script or file that does not exist.
- **Releases.** Each prebuilt `puritanical-tools` binary on the [releases page](https://github.com/yungSNAT/Puritanical/releases) has a `SHA256SUMS` entry and a signed provenance attestation: `gh attestation verify <binary> --repo yungSNAT/Puritanical`. [Steps](INSTALL.md)
- **Scans.** CodeQL, OSV-Scanner, Codacy, SonarQube Cloud, OpenSSF Scorecard and OpenSSF Best Practices results are behind the badges at the top.

These checks show the code works as written. They do not measure token or cost savings; see [the usage notes](docs/usage.md) for what has and has not been measured. The savings that `--stats` counts are trims made before a tool result is first sent to the model, so they cannot invalidate a cached prompt prefix. [Details](docs/usage.md#where-the-savings-show-up)

## FAQ

**How do I remove it?** Run `npx --allow-git=root github:yungSNAT/Puritanical --uninstall`. Add `--dry-run` to either command to preview. [All install routes](INSTALL.md)

**Will it make the agent write clever one-liners?** No. It prefers the plainest code that meets the request, and deleting code over adding it.

**Does it skip safety work to keep a change small?** No. Input validation, security, accessibility and error handling that prevents data loss stay.

**Can the output compressor drop a line I needed?** It is built not to: error-looking lines are kept, `Read` and `Edit` output stays exact and each tier has a switch. If it does, file an issue. [Details](docs/usage.md#faq)

**Which agents does it support, and what does it need?** 13 agents, listed in [INSTALL.md](INSTALL.md). The installer needs Node.js 18 or later.

**Is it on npm?** Yes: [`@yungsnat/puritanical`](https://www.npmjs.com/package/@yungsnat/puritanical) (`npx @yungsnat/puritanical`), or install from GitHub with `npx --allow-git=root github:yungSNAT/Puritanical`.

## Development

Edit the [canonical skill](skills/puritanical/SKILL.md) and `BODY` in [tools/src/rules.rs](tools/src/rules.rs), then run `npm run build:rules` to regenerate its copies. Run the following checks from the clone.

```powershell
npm test
npm run check:rules
npm run check:readme-art
```

The generators and benchmark analysis are a Rust crate in [tools/](tools/); `cd tools && cargo test` runs its tests.

### Project checks

The test suite runs on Node.js 18, 20 and 22, and the [Rust workflow](.github/workflows/rust.yml) checks the tools crate on Linux, Windows and macOS and the Wasm core on Linux and Windows. The [test workflow](.github/workflows/test.yml) holds the Node 22 run to 100% line coverage and sends its report to Codecov, beside the reports for both Rust crates, and runs the quality grader's code answers inside its bubblewrap sandbox. CodeQL scans JavaScript, TypeScript, Python and GitHub Actions. OSV-Scanner checks dependency lockfiles for published advisories. The Codacy badge shows the hosted project grade. The [Codacy CLI workflow](https://github.com/yungSNAT/Puritanical/actions/workflows/codacy.yml) also publishes a downloadable report for each run. OpenSSF Scorecard assesses repository practices and the OpenSSF Best Practices badge records self-certified passing criteria. The dependency badge tracks the Rust `tools/` crate (`core/` has 0 runtime dependencies). The release badge reads the GitHub release feed and the npm badge reads the `@yungsnat/puritanical` package on npm.

## Credits

Ryan Duguid maintains Puritanical. Jay Pokale wrote the upstream plugin. The prose rules adapt [Laconic](https://github.com/yungSNAT/Laconic), also by Ryan Duguid, under Apache-2.0. The original Puritanical banner uses Cascadia Mono and Besley lettering. [Upstream and third-party credits](NOTICE)

## Licence

Ryan Duguid's code is under Apache-2.0; see [LICENSE](LICENSE). If you redistribute this work or build on it, keep the attribution in [NOTICE](NOTICE). Code from Chisle, which this repository forks, and the caveman and ponytail portions it carries remain under the MIT License; [NOTICE](NOTICE) holds their notices. Earlier commits keep the licence their LICENSE file named. The restored banner artwork is © 2026 Ryan Duguid and carries its original [Apache 2.0 licence](.github/assets/LICENSE-banner.txt). Its lettering uses glyphs distributed under SIL OFL 1.1.

Scripture quoted by permission. Quotations designated (NET) are from the NET Bible® copyright ©1996, 2019 by Biblical Studies Press, L.L.C. All rights reserved.

---

<p align="center"><sub><i>'Do not add a thing to what I command you nor subtract from it.'</i> Deuteronomy 4:2 (<a href="https://netbible.org/">NET</a>)<br>Maintained by <a href="https://github.com/yungSNAT">yungSNAT</a>. <i>Ad gloriam eius, non meam.</i></sub></p>
