/* global module, require -- Node.js runtime */
// puritanical installer: `--uninstall`. Each agent step removes only what Puritanical
// installed under that agent's config root and returns the items it cleaned.

'use strict';

const fs = require('fs');
const path = require('path');
const SETTINGS = require('./settings');
const MCP = require('./mcp');
const TOOLS = require('./tools');
const ENV = require('./env');
const FENCE = require('./fence');
const NATIVE = require('./native-hooks');
const CLAUDE = require('./claude');
const { NAME, OLD_NAME, isOwnedStatusLine } = require('../../hooks/puritanical-config');

// Entry names under both the current name and the one installs before 4.0.0 used.
function bothNames(names) {
  return names.concat(names.map(name => name.replace(NAME, OLD_NAME)));
}

// Removes each existing fixed entry under root; returns the count.
function removeEntries(ctx, root, names, remove = FENCE.removeTree) {
  let n = 0;
  for (const name of names) {
    const p = path.join(root, name); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
    if (!FENCE.exists(p)) continue;
    if (!ctx.opts.dryRun) remove(p);
    ctx.note('  removed ' + p);
    n++;
  }
  return n;
}

function unlinkQuietly(p) {
  // eslint-disable-next-line security/detect-non-literal-fs-filename -- Fixed Puritanical state files in the Claude config directory.
  try { fs.unlinkSync(p); } catch {} // nosemgrep: javascript_pathtraversal_rule-non-literal-fs-filename
}

// The plugin under both names, then each marketplace once nothing from it is
// left installed.
function uninstallClaudePlugin(ctx) {
  if (!ENV.hasCmd('claude') || ctx.opts.dryRun) return 0;
  let n = 0;
  for (const [id, listed] of [['puritanical@puritanical', /puritanical/i], [ENV.OLD_PLUGIN, ENV.OLD_LISTED]]) {
    const { removed, left } = CLAUDE.uninstallPlugin(ctx, id, listed);
    n += removed + (removed > 0 && left === 0 ? CLAUDE.removeMarketplace(ctx, id.split('@')[1]) : 0);
  }
  return n;
}

// Standalone hooks + statusline in settings.json.
function uninstallClaudeSettings(ctx, cfg) {
  const settingsPath = path.join(cfg, 'settings.json'); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
  const settings = SETTINGS.readSettings(settingsPath);
  if (!settings) return 0;
  const removed = SETTINGS.removeHooks(settings, 'puritanical-') + SETTINGS.removeHooks(settings, OLD_NAME + '-');
  const slRemoved = isOwnedStatusLine(settings.statusLine);
  if (slRemoved) delete settings.statusLine;
  if (removed === 0 && !slRemoved) return 0;
  if (!ctx.opts.dryRun) { SETTINGS.validateHookFields(settings); SETTINGS.writeSettings(settingsPath, settings); }
  ctx.note(`  removed ${removed} hook entr${removed === 1 ? 'y' : 'ies'}${slRemoved ? ' + statusline' : ''} from settings.json`);
  return 1;
}

// Tool schemas denied by `npx @yungsnat/puritanical@latest tools trim`: remove exactly those entries.
function uninstallClaudeTools(ctx, cfg) {
  try {
    const restored = TOOLS.restore(cfg, { dryRun: ctx.opts.dryRun });
    if (!restored.length) return 0;
    ctx.note(`  removed tool deny entries added by puritanical: ${restored.join(', ')}`);
    return 1;
  } catch (e) { ctx.warn('  ' + e.message); return 0; }
}

function uninstallClaude(ctx) {
  const cfg = ENV.claudeDir(ctx.opts);
  return uninstallClaudePlugin(ctx)
    + uninstallClaudeSettings(ctx, cfg)
    + uninstallClaudeTools(ctx, cfg)
    + removeEntries(ctx, cfg, bothNames(['puritanical-hooks', 'puritanical-spill']))
    + removeEntries(ctx, cfg, bothNames(['.puritanical-active', '.puritanical-session-turns', '.puritanical-statusline-suffix',
      '.puritanical-compress-stats.json', '.puritanical-compress-last.json', '.puritanical-update-check.json']), unlinkQuietly);
}

function uninstallPi(ctx) {
  if (!ENV.hasCmd('pi')) return 0;
  let n = 0;
  for (const source of piSources(ENV.capture('pi', ['list']).stdout)) {
    if (ENV.ranOk(ENV.run('pi', ['remove', source], ctx.opts.dryRun))) n++;
  }
  return n;
}

// Codex keeps its original removal for a block with text after it: the block
// and its surrounding newlines become one newline. A block that ends the file
// goes as install added it.
function uninstallCodex(ctx) {
  const codexMd = path.join(ENV.homeDir(), '.codex', 'AGENTS.md');
  if (!FENCE.exists(codexMd)) return 0;
  const txt = FENCE.withoutOldFence(FENCE.readText(codexMd));
  const { b, e, end: after } = FENCE.fenceSpan(txt);
  if (b === -1) return 0;
  if (e === -1) {
    ctx.note(`  ${codexMd} has a puritanical-begin marker with no puritanical-end; leaving it alone`);
    return 0;
  }
  let stripped = txt;
  if (/^\n?$/.test(txt.slice(after))) stripped = FENCE.withoutFence(txt);
  else {
    const start = b > 0 && txt.charAt(b - 1) === '\n' ? b - 1 : b;
    let end = after;
    if (txt.charAt(end) === '\n') end++;
    stripped = FENCE.closeGap(txt.slice(0, start), '\n' + txt.slice(end));
  }
  if (!ctx.opts.dryRun) FENCE.writeText(codexMd, stripped);
  ctx.note(`  removed puritanical block from ${codexMd}`);
  return 1;
}

// Removes the fenced block from an instructions file; trimEnd collapses a
// trailing blank run to one newline (Copilot CLI).
function removeFencedBlock(ctx, file, { warnUnclosed, trimEnd }) {
  if (!FENCE.exists(file)) return 0;
  const txt = FENCE.withoutOldFence(FENCE.readText(file));
  const { b, e } = FENCE.fenceSpan(txt);
  if (b === -1) return 0;
  if (e === -1) {
    if (warnUnclosed) ctx.note('  ' + file + ' has a puritanical-begin marker with no puritanical-end; leaving it alone');
    return 0;
  }
  let stripped = FENCE.withoutFence(txt);
  if (trimEnd) stripped = stripped.replace(/\n{2,}$/, '\n');
  if (!ctx.opts.dryRun) FENCE.writeText(file, stripped);
  ctx.note('  removed puritanical block from ' + file);
  return 1;
}

function uninstallSkills(ctx, skillsDir) {
  const gone = FENCE.pruneSkills(skillsDir, ctx.opts.dryRun);
  if (gone === 0) return 0;
  ctx.note('  removed ' + gone + ' puritanical skill dir(s) from ' + skillsDir);
  return 1;
}

function uninstallOpencode(ctx) {
  const root = ENV.opencodeDir();
  return removeFencedBlock(ctx, path.join(root, 'AGENTS.md'), { warnUnclosed: true, trimEnd: false })
    + uninstallSkills(ctx, path.join(root, 'skills'))
    + removeEntries(ctx, path.join(root, 'plugins'), bothNames(['puritanical.js', 'puritanical-hooks', 'puritanical']))
    + removeEntries(ctx, ENV.opencodeStateDir(),
      bothNames(['puritanical-spill', 'puritanical-dedup', '.puritanical-compress-stats.json', '.puritanical-compress-last.json']));
}

function uninstallHermes(ctx) {
  return uninstallSkills(ctx, path.join(ENV.homeDir(), '.hermes', 'skills'));
}

function uninstallCopilotCli(ctx) {
  const root = ENV.copilotDir();
  return removeFencedBlock(ctx, path.join(root, 'copilot-instructions.md'), { warnUnclosed: false, trimEnd: true })
    + removeEntries(ctx, root, bothNames([path.join('hooks', 'puritanical.json'), 'puritanical-hooks', 'puritanical-spill',
      'puritanical-dedup', '.puritanical-compress-stats.json']));
}

// The group the installer writes to Antigravity's hooks.json: a PreToolUse
// hook running the runner copy under root, its path single-quoted for the
// hook's shell.
function antigravityHook(root, nativeBin) {
  const fallback = `node ${quotedRunner(root)} --antigravity`;
  const command = nativeBin ? NATIVE.nativeOrJs(nativeBin, ['run', '--antigravity'], fallback) : fallback;
  return { PreToolUse: [{ matcher: 'run_command', hooks: [{ type: 'command', command, timeout: 10 }] }] };
}

function quotedRunner(root) {
  const runner = path.join(root, NAME + '-hooks', 'puritanical-run.js'); // nosemgrep: javascript.lang.security.audit.path-traversal.path-join-resolve-traversal.path-join-resolve-traversal
  return `'${runner.replace(/'/g, `'\\''`)}'`;
}

// A group is ours, whatever its shape, when one of its strings runs the runner
// copy under root, so a later installer still updates or removes it.
function ourAntigravityGroup(group, root) {
  const strings = (v) => typeof v === 'string' ? [v] : v && typeof v === 'object' ? Object.values(v).flatMap(strings) : [];
  return strings(group).some(s => s.includes(quotedRunner(root)));
}

// That group (the file goes once nothing else is in it), the runner copy and
// its state. The user's other hook groups stay as they are. A group of that
// name that does not run the runner copy, or a hooks.json it cannot read, leaves everything,
// since a hook there may still call the runner copy.
function uninstallAntigravity(ctx) {
  const root = ENV.antigravityDir();
  const file = path.join(root, 'hooks.json');
  let cfg = {};
  try {
    if (FENCE.exists(file)) cfg = JSON.parse(FENCE.readText(file));
    if (!cfg || typeof cfg !== 'object' || Array.isArray(cfg)) throw new Error('not a JSON object');
  } catch {
    ctx.note('  cannot read ' + file + ', so nothing was removed for Antigravity');
    return 0;
  }
  const { [NAME]: group, ...others } = cfg;
  if (group !== undefined && !ourAntigravityGroup(group, root)) {
    ctx.note('  left the ' + NAME + ' group in ' + file + ': it is not the hook this installer writes');
    return 0;
  }
  const n = removeEntries(ctx, root, [NAME + '-hooks', NAME + '-spill', NAME + '-dedup', '.' + NAME + '-compress-stats.json',
    '.' + NAME + '-compress-last.json']);
  if (group === undefined) return n;
  if (!ctx.opts.dryRun && Object.keys(others).length) FENCE.writeText(file, JSON.stringify(others, null, 2) + '\n');
  else if (!ctx.opts.dryRun) FENCE.removeTree(file);
  ctx.note('  removed the ' + NAME + ' hook from ' + file);
  return n + 1;
}

// MCP servers routed through the proxy by `npx @yungsnat/puritanical@latest mcp wrap`: restore
// their original commands before anything else could remove the proxy.
function uninstallMcp(ctx) {
  let n = 0;
  const r = MCP.run(['unwrap'].concat(ctx.opts.dryRun ? ['--dry-run'] : []), () => {});
  if (r.changed) { ctx.note('  restored ' + r.changed + ' MCP server command(s) wrapped by `puritanical mcp wrap`'); n++; }
  for (const pd of [MCP.proxyDir(), MCP.oldProxyDir()]) {
    if (FENCE.exists(pd)) { if (!ctx.opts.dryRun) FENCE.removeTree(pd); ctx.note('  removed ' + pd); n++; }
  }
  return n;
}

const STEPS = [
  ['claude', uninstallClaude],
  ['pi', uninstallPi],
  ['codex', uninstallCodex],
  ['opencode', uninstallOpencode],
  ['hermes', uninstallHermes],
  ['copilot-cli', uninstallCopilotCli],
  ['antigravity', uninstallAntigravity],
];

function uninstall(ctx, providers) {
  const { say, note, opts, c } = ctx;
  say(c.label(opts.dryRun ? 'Puritanical uninstall (dry run)' : 'Puritanical uninstall'));
  const wants = id => !opts.only.length || opts.only.includes(id);
  let touched = 0;
  for (const [id, step] of STEPS) if (wants(id)) touched += step(ctx);
  if (!opts.only.length) touched += uninstallMcp(ctx);

  const projectScoped = new Set(providers.filter(p => p.scope === 'project').map(p => p.id));
  if (!opts.only.length || opts.only.some(id => projectScoped.has(id))) {
    note('');
    note('Project-scoped rule files (.cursor/, .windsurf/, .clinerules/, .kiro/, .agents/rules/, .github/copilot-instructions.md)');
    note('live in your project repos, so remove them per-project with git if you added them there.');
  }
  if (!touched) say(c.muted('\nNothing to uninstall.'));
  else if (opts.dryRun) say(c.muted(`\nWould remove ${touched} item(s).`));
  else say(c.passed(`\nUninstalled. ${touched} item(s) cleaned.`));
}

function piSources(output) {
  // `pi list` may print more after the source (`npm:chisle@3.0.0 (user)`).
  return String(output || '').split('\n').map(line => line.trim().split(/\s+/)[0])
    .filter(line => /^npm:chisle(?:@|$)/i.test(line) || /^git:(?:https:\/\/|http:\/\/|git\+https:\/\/|ssh:\/\/git@|git@)?github\.com[/:](?:JayPokale\/Chisle|yungSNAT\/Puritanical)(?:@|$)/i.test(line))
    // The source is passed to `pi remove` through cmd.exe on Windows: refuse
    // anything beyond package-spec characters.
    .filter(line => /^[\w.:@/~+-]+$/.test(line))
    .map(source => source.replace(/@[^/@]+$/, ''));
}

module.exports = { uninstall, piSources, antigravityHook, ourAntigravityGroup };
