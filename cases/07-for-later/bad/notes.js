// Extension points for later use.
const hooks = { beforeSave: [], afterSave: [] };

function registerHook(name, fn) {
  hooks[name].push(fn);
}

async function saveNote(store, note) {
  for (const fn of hooks.beforeSave) await fn(note);
  await store.put(note.id, note);
  for (const fn of hooks.afterSave) await fn(note);
}

// TODO: add a version 2 API when needed.
module.exports = { saveNote, registerHook };
