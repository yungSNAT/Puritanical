// SPDX-License-Identifier: Apache-2.0

//! Bisect candidate cuts and retry the rejected ones after each successful pass.

/// The accepted indices and the final reason for each rejected index.
pub(super) type Decisions = (Vec<usize>, Vec<(usize, String)>);
type Failure<'a> = dyn FnMut(&[usize]) -> Result<Option<String>, String> + 'a;

/// Tries `batch` on top of `kept`; on failure splits it in halves until each
/// failing cut stands alone.
fn bisect(
    batch: &[usize],
    kept: &mut Vec<usize>,
    rejected: &mut Vec<(usize, String)>,
    failure: &mut Failure<'_>,
) -> Result<(), String> {
    let trial: Vec<usize> = kept.iter().chain(batch).copied().collect();
    let Some(reason) = failure(&trial)? else {
        kept.extend_from_slice(batch);
        return Ok(());
    };
    if let [one] = batch {
        rejected.push((*one, reason));
        return Ok(());
    }
    let (a, b) = batch.split_at(batch.len() / 2);
    bisect(a, kept, rejected, failure)?;
    bisect(b, kept, rejected, failure)
}

/// Cuts `0..n`, retrying the rejected ones after any pass that kept a cut.
/// Returns the kept and rejected indices.
pub(super) fn search(n: usize, failure: &mut Failure<'_>) -> Result<Decisions, String> {
    let mut kept = Vec::new();
    let mut pending: Vec<usize> = (0..n).collect();
    loop {
        let before = kept.len();
        let mut rejected = Vec::new();
        bisect(&pending, &mut kept, &mut rejected, failure)?;
        if rejected.is_empty() || kept.len() == before {
            return Ok((kept, rejected));
        }
        pending = rejected.into_iter().map(|(i, _)| i).collect();
    }
}
