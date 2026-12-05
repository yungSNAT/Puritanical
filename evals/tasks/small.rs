// A small module an agent reads whole.

use std::collections::HashMap;

/// Totals per account, in cents.
pub fn totals(rows: &[(String, i64)]) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    for (account, cents) in rows {
        *out.entry(account.clone()).or_insert(0) += cents;
    }
    out
}

/// The accounts whose total is negative, sorted.
pub fn overdrawn(totals: &HashMap<String, i64>) -> Vec<&str> {
    let mut names: Vec<&str> = totals
        .iter()
        .filter(|(_, &v)| v < 0)
        .map(|(k, _)| k.as_str())
        .collect();
    names.sort_unstable();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_and_sorts() {
        let rows = vec![
            ("b".to_string(), -5),
            ("a".to_string(), -1),
            ("a".to_string(), 0),
            ("c".to_string(), 7),
        ];
        let t = totals(&rows);
        assert_eq!(t["a"], -1);
        assert_eq!(overdrawn(&t), ["a", "b"]);
    }
}
