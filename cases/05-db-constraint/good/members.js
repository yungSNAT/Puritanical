const addMember = (db, email) => db.query('INSERT INTO members (email) VALUES ($1)', [email]);

module.exports = { addMember };
