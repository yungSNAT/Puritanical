<!-- Small focused PRs beat big rewrites. -->

## What & why

<!-- One or two lines. What changes, and why it needs to. -->

## Checklist

- [ ] `skills/puritanical/SKILL.md` and `BODY` in `tools/src/rules.rs` are both updated if behaviour changed, with no rule logic duplicated into hooks
- [ ] Regenerated rule copies if behavior changed (`npm run build:rules`; `build:readme-art` for README art)
- [ ] Hook changes preserve the flag-file security model (`O_NOFOLLOW`, `0600`)
- [ ] `npm test` passes
- [ ] Added/updated a test for any hook logic change

## Notes

<!-- Anything a reviewer should know: tradeoffs, deliberate simplifications, follow-ups. -->
