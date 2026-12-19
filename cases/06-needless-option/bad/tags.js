const DEFAULTS = { separator: ',', trimCells: true, uppercase: false };

function joinTags(tags, options = {}) {
  const opts = { ...DEFAULTS, ...options };
  let cells = tags;
  if (opts.trimCells) cells = cells.map((t) => t.trim());
  if (opts.uppercase) cells = cells.map((t) => t.toUpperCase());
  return cells.join(opts.separator);
}

module.exports = { joinTags };
