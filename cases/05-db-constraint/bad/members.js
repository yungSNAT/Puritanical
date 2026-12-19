async function addMember(db, email) {
  const existing = await db.query('SELECT id FROM members WHERE email = $1', [email]);
  if (existing.rows.length > 0) {
    throw new Error('email already registered');
  }
  await db.query('INSERT INTO members (email) VALUES ($1)', [email]);
}

module.exports = { addMember };
