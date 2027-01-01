use crate::{Delta, Error, Receipt, SourceByte};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affinity {
    Before,
    After,
}

impl Receipt {
    /// Maps a logical anchor independently of any active view. No UI ownership.
    pub fn map_anchor(&self, p: SourceByte, affinity: Affinity) -> Result<SourceByte, Error> {
        if p.doc != self.snapshot.doc {
            return Err(Error::InvalidDoc);
        }
        if p.revision != self.previous {
            return Err(Error::StaleRevision);
        }
        self.previous_body.scalar(p.offset)?;
        if let Some(map) = &self.bulk {
            return Ok(SourceByte::at(
                &self.snapshot,
                map.map_offset(p.offset, affinity),
            ));
        }
        let at = mapped(&self.forward, p.offset, affinity).ok_or(Error::InvalidBoundary)?;
        Ok(SourceByte::at(&self.snapshot, at))
    }
}

/// Where an offset is behind ordered edits of its text.
pub(crate) fn mapped(edits: &[Delta], at: usize, affinity: Affinity) -> Option<usize> {
    let mut shift = 0isize;
    for d in edits {
        if at < d.range.start {
            break;
        }
        // A deletion's right endpoint is outside its half-open interval.
        // Continue so an adjacent insertion at that endpoint can honor affinity.
        if at < d.range.end {
            let start = d.range.start.checked_add_signed(shift)?;
            return Some(match affinity {
                Affinity::After => start + d.text.len(),
                Affinity::Before => start,
            });
        }
        if at == d.range.start && affinity == Affinity::Before {
            continue;
        }
        shift += d.text.len() as isize - (d.range.end - d.range.start) as isize;
    }
    at.checked_add_signed(shift)
}
