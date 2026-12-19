// Runs inside the caller's transaction: a throw makes the caller roll back every change.
async function applyStockChanges(tx, changes) {
  for (const change of changes) {
    await tx.adjust(change.item, change.delta);
  }
}

module.exports = { applyStockChanges };
