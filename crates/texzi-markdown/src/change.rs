//! One source-backed proposal. All ranges are UTF-8 byte offsets on the old
//! logical source; the selection and replacement witnesses refer to the new one.
//! The adapter supplies the intent's write scope separately from its candidate.
use std::ops::Range;

pub type SourceEdit = (Range<usize>, String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChangeBase<Id> {
    /// Identifies the document instance and its invoking view/session.
    pub owner: Id,
    pub revision: u64,
    pub view_epoch: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeError {
    StaleOwner,
    StaleRevision,
    StaleView,
    InvalidRange,
    Overlap,
    OutsideIntent,
    SourceMismatch,
    CandidateMismatch,
}

struct Witness<'a> {
    range: Range<usize>,
    bytes: &'a str,
}

struct ExpectedEdit<'a> {
    old: Range<usize>,
    inserted: &'a str,
    // Store omits unchanged edits, except when their EOL provenance changes.
    may_be_omitted: bool,
}

pub struct PreparedChange<'a, Id> {
    base: ChangeBase<Id>,
    old_len: usize,
    witnesses: Vec<Witness<'a>>,
    edits: Vec<SourceEdit>,
    receipt: ExpectedChange<'a>,
}

pub struct ExpectedChange<'a> {
    len: usize,
    edits: Vec<ExpectedEdit<'a>>,
}

impl<'a, Id: Eq> PreparedChange<'a, Id> {
    pub fn prepare(
        base: ChangeBase<Id>,
        old: &'a str,
        candidate: &'a str,
        scope: &[Range<usize>],
        edits: Vec<SourceEdit>,
    ) -> Result<Self, ChangeError> {
        if scope.iter().any(|r| old.get(r.clone()).is_none()) {
            return Err(ChangeError::InvalidRange);
        }
        let mut witnesses = Vec::with_capacity(edits.len());
        let mut expected = Vec::with_capacity(edits.len());
        let (mut old_end, mut new_end) = (0, 0usize);
        let mut last_start = None;
        for (range, text) in &edits {
            let before = old.get(range.clone()).ok_or(ChangeError::InvalidRange)?;
            if range.start < old_end || last_start == Some(range.start) {
                return Err(ChangeError::Overlap);
            }
            if !scope
                .iter()
                .any(|r| r.start <= range.start && range.end <= r.end)
            {
                return Err(ChangeError::OutsideIntent);
            }
            let start = new_end
                .checked_add(range.start - old_end)
                .ok_or(ChangeError::CandidateMismatch)?;
            if candidate.get(new_end..start) != Some(&old[old_end..range.start]) {
                return Err(ChangeError::CandidateMismatch);
            }
            new_end = start
                .checked_add(text.len())
                .ok_or(ChangeError::CandidateMismatch)?;
            let inserted = candidate
                .get(start..new_end)
                .ok_or(ChangeError::CandidateMismatch)?;
            if inserted != text || text.contains('\r') {
                return Err(ChangeError::CandidateMismatch);
            }
            // Include one scalar on each available side: an insertion's old
            // slice is empty and by itself cannot witness its source position.
            let from = old[..range.start]
                .char_indices()
                .next_back()
                .map_or(range.start, |v| v.0);
            let to = range.end + old[range.end..].chars().next().map_or(0, char::len_utf8);
            witnesses.push(Witness {
                range: from..to,
                bytes: &old[from..to],
            });
            expected.push(ExpectedEdit {
                old: range.clone(),
                inserted,
                may_be_omitted: before == inserted,
            });
            old_end = range.end;
            last_start = Some(range.start);
        }
        if candidate.get(new_end..) != Some(&old[old_end..]) {
            return Err(ChangeError::CandidateMismatch);
        }
        Ok(Self {
            base,
            old_len: old.len(),
            witnesses,
            edits,
            receipt: ExpectedChange {
                len: candidate.len(),
                edits: expected,
            },
        })
    }

    /// Re-read the live binding and bounded source spans immediately before
    /// handing the edits to Store. The planner retains no mutation capability.
    pub fn into_submission(
        self,
        current: ChangeBase<Id>,
        len: usize,
        mut matches: impl FnMut(Range<usize>, &str) -> bool,
    ) -> Result<(Vec<SourceEdit>, ExpectedChange<'a>), ChangeError> {
        if self.base.owner != current.owner {
            return Err(ChangeError::StaleOwner);
        }
        if self.base.revision != current.revision {
            return Err(ChangeError::StaleRevision);
        }
        if self.base.view_epoch != current.view_epoch {
            return Err(ChangeError::StaleView);
        }
        if len != self.old_len
            || self
                .witnesses
                .iter()
                .any(|w| !matches(w.range.clone(), w.bytes))
        {
            return Err(ChangeError::SourceMismatch);
        }
        Ok((self.edits, self.receipt))
    }
}

impl ExpectedChange<'_> {
    /// `actual` is the Store receipt in ascending old-source order.
    pub fn matches<'r>(
        &self,
        len: usize,
        actual: impl IntoIterator<Item = (&'r Range<usize>, &'r str)>,
    ) -> bool {
        let mut actual = actual.into_iter().peekable();
        if self.len != len {
            return false;
        }
        for expected in &self.edits {
            if actual
                .peek()
                .is_some_and(|(r, s)| *r == &expected.old && *s == expected.inserted)
            {
                actual.next();
            } else if !expected.may_be_omitted {
                return false;
            }
        }
        actual.next().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: ChangeBase<(u32, u32)> = ChangeBase {
        owner: (17, 6),
        revision: 4,
        view_epoch: 2,
    };

    #[test]
    fn same_rendered_text_keeps_its_own_source_and_receipt() {
        let old = "A&#38;B A\\&B A&amp;B";
        let target = "A&#38;C A\\&B A&amp;字";
        let first = old.find('B').unwrap();
        let last = old.rfind('B').unwrap();
        let scopes = [first..first + 1, last..last + 1];
        let plan = PreparedChange::prepare(
            BASE,
            old,
            target,
            &scopes,
            vec![
                (scopes[0].clone(), "C".into()),
                (scopes[1].clone(), "字".into()),
            ],
        )
        .unwrap();
        let (edits, expected) = plan
            .into_submission(BASE, old.len(), |r, s| old.get(r) == Some(s))
            .unwrap();
        assert!(expected.matches(target.len(), edits.iter().map(|(r, s)| (r, s.as_str()))));
        assert!(!expected.matches(
            target.len(),
            edits.iter().rev().map(|(r, s)| (r, s.as_str()))
        ));
        assert!(!expected.matches(target.len(), [(&scopes[1], "字")]));
    }

    #[test]
    fn reject_wrong_scope_invalid_boundaries_overlaps_and_changes_outside_the_splice() {
        let old = "αXY";
        let reason = |target: &str, edits| {
            PreparedChange::prepare(BASE, old, target, &[2..3], edits)
                .err()
                .unwrap()
        };
        assert_eq!(
            reason("αXY!", vec![(4..4, "!".into())]),
            ChangeError::OutsideIntent
        );
        assert_eq!(
            reason("αZY", vec![(1..3, "Z".into())]),
            ChangeError::InvalidRange
        );
        assert_eq!(
            reason("αZ!", vec![(2..3, "Z".into())]),
            ChangeError::CandidateMismatch
        );
        assert_eq!(
            reason("αABXY", vec![(2..2, "A".into()), (2..2, "B".into())]),
            ChangeError::Overlap
        );
        assert_eq!(
            reason("αZX", vec![(2..3, "Z".into()), (2..3, "X".into())]),
            ChangeError::Overlap
        );
    }

    #[test]
    fn a_stale_view_or_an_insert_with_changed_neighbours_cannot_submit() {
        let old = "甲ab";
        let reason = |current, live: &str| {
            let p = PreparedChange::prepare(BASE, old, "甲aXb", &[4..4], vec![(4..4, "X".into())])
                .unwrap();
            p.into_submission(current, live.len(), |r, s| live.get(r) == Some(s))
                .err()
                .unwrap()
        };
        assert_eq!(
            reason(
                ChangeBase {
                    owner: (18, 6),
                    ..BASE
                },
                old
            ),
            ChangeError::StaleOwner
        );
        assert_eq!(
            reason(
                ChangeBase {
                    owner: (17, 7),
                    ..BASE
                },
                old
            ),
            ChangeError::StaleOwner
        );
        assert_eq!(
            reason(
                ChangeBase {
                    revision: 6,
                    ..BASE
                },
                old
            ),
            ChangeError::StaleRevision
        );
        assert_eq!(
            reason(
                ChangeBase {
                    view_epoch: 3,
                    ..BASE
                },
                old
            ),
            ChangeError::StaleView
        );
        assert_eq!(reason(BASE, "甲ac"), ChangeError::SourceMismatch);
    }
}
