// Returns the distinct values of a list, in first-seen order.
function uniqueValues(list) {
  const seen = {};
  const result = [];
  for (let i = 0; i < list.length; i++) {
    const key = typeof list[i] + ':' + String(list[i]);
    if (!seen[key]) {
      seen[key] = true;
      result.push(list[i]);
    }
  }
  return result;
}

module.exports = { uniqueValues };
