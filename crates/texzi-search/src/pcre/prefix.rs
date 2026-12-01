use super::{Budget, Options, RegexError, RegexQuery, RegexSubject, Rope, Scope, VisitError, wire};
use std::{env, ops::Range};

/// Compile in the usual isolated worker even when there are no files to search.
pub fn validate_pattern(
    pattern: &str,
    options: Options,
    budget: &Budget<'_>,
) -> Result<(), RegexError> {
    let subject = RegexSubject::stage(&Rope::new(), budget)?;
    let query = RegexQuery {
        pattern,
        options,
        scope: &Scope::Document,
    };
    subject.replay(query, wire::Operation::Validate, budget)
}

impl RegexSubject {
    /// Return the first `limit` matches and whether there was at least one more.
    /// A zero limit probes for a match. An exact fit remains a complete result.
    pub fn prefix_ranges(
        &self,
        query: RegexQuery<'_>,
        limit: usize,
        budget: &Budget<'_>,
    ) -> Result<(Vec<Range<usize>>, bool), RegexError> {
        let request = self.request(query, wire::Operation::Prefix { limit })?;
        let executable = env::current_exe().map_err(|_| RegexError::Launch)?;
        self.sessions
            .exchange(
                &executable,
                &self.rope,
                &request,
                budget,
                |reader, active| {
                    let mut ranges = Vec::new();
                    let mut frame = Vec::new();
                    let mut next_min = 0;
                    loop {
                        match wire::next_frame(reader, &mut frame)? {
                            wire::BATCH if !frame.is_empty() && frame.len().is_multiple_of(8) => {
                                active()?;
                                let count = frame.len() / 8;
                                if count > limit - ranges.len() {
                                    return Err(RegexError::Worker.into());
                                }
                                ranges
                                    .try_reserve(count)
                                    .map_err(|_| RegexError::Resource)?;
                                for pair in frame.chunks_exact(8) {
                                    let range = wire::get_range(pair, self.len)?
                                        .ok_or(RegexError::Worker)?;
                                    if range.start < next_min {
                                        return Err(RegexError::Worker.into());
                                    }
                                    next_min = range.end + usize::from(range.is_empty());
                                    ranges.push(range);
                                }
                            }
                            wire::COUNT => {
                                let bytes = frame
                                    .as_slice()
                                    .try_into()
                                    .map_err(|_| RegexError::Worker)?;
                                let observed = u64::from_le_bytes(bytes);
                                if observed == ranges.len() as u64 {
                                    return Ok((ranges, false));
                                }
                                if ranges.len() == limit && observed == ranges.len() as u64 + 1 {
                                    return Ok((ranges, true));
                                }
                                return Err(RegexError::Worker.into());
                            }
                            _ => return Err(RegexError::Worker.into()),
                        }
                    }
                },
            )
            .map_err(VisitError::into_search)
    }
}
