const saveNote = (store, note) => store.put(note.id, note);

module.exports = { saveNote };
