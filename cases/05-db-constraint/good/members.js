async function addMember(db, email) {
  const sql = 'INSERT INTO members (email) VALUES ($1) ON CONFLICT (email) DO NOTHING';
  const { rowCount } = await db.query(sql, [email]);
  if (rowCount === 0) throw new Error('email already registered');
}

module.exports = { addMember };
