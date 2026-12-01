use super::{Budget, Options, RegexError, RegexQuery, RegexSubject, Rope, Scope, VisitError, wire};
use std::{env, io::Read, ops::Range};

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

#[derive(Debug)]
pub struct PrefixFailure {
    /// Only complete, verified batches received before the failure.
    pub ranges: Vec<Range<usize>>,
    pub error: RegexError,
}

impl std::fmt::Display for PrefixFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for PrefixFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl From<RegexError> for PrefixFailure {
    fn from(error: RegexError) -> Self {
        Self {
            ranges: Vec::new(),
            error,
        }
    }
}

impl RegexSubject {
    /// Return the first `limit` matches and whether there was at least one more.
    /// A zero limit probes for a match. An exact fit remains a complete result.
    pub fn prefix_ranges(
        &self,
        query: RegexQuery<'_>,
        limit: usize,
        budget: &Budget<'_>,
    ) -> Result<(Vec<Range<usize>>, bool), PrefixFailure> {
        let request = self.request(query, wire::Operation::Prefix { limit })?;
        let executable = env::current_exe().map_err(|_| RegexError::Launch)?;
        let mut verified = Vec::new();
        let outcome = self
            .sessions
            .exchange(
                &executable,
                &self.rope,
                &request,
                budget,
                |reader, active| {
                    read_prefix(reader, &self.rope, limit, &mut verified, active)
                        .map_err(VisitError::Search)
                },
            )
            .map_err(VisitError::into_search);
        match outcome {
            Ok(more) => Ok((verified, more)),
            Err(error) => Err(PrefixFailure {
                ranges: verified,
                error,
            }),
        }
    }
}

fn read_prefix(
    reader: &mut impl Read,
    subject: &Rope,
    limit: usize,
    verified: &mut Vec<Range<usize>>,
    active: &dyn Fn() -> Result<(), RegexError>,
) -> Result<bool, RegexError> {
    let mut frame = Vec::new();
    let mut batch = Vec::new();
    let mut next_min = 0;
    let mut chunk = "";
    let mut chunk_start = 0;
    let mut boundary = |byte: usize| {
        if byte < chunk_start || byte > chunk_start + chunk.len() {
            let (bytes, start, ..) = subject.chunk_at_byte(byte);
            chunk = bytes;
            chunk_start = start;
        }
        chunk.is_char_boundary(byte - chunk_start)
    };
    loop {
        match wire::next_frame(reader, &mut frame)? {
            wire::BATCH if !frame.is_empty() && frame.len().is_multiple_of(8) => {
                active()?;
                let count = frame.len() / 8;
                if count > limit - verified.len() {
                    return Err(RegexError::Worker);
                }
                batch.try_reserve(count).map_err(|_| RegexError::Resource)?;
                for pair in frame.chunks_exact(8) {
                    let range =
                        wire::get_range(pair, subject.len_bytes())?.ok_or(RegexError::Worker)?;
                    if range.start < next_min || !boundary(range.start) || !boundary(range.end) {
                        return Err(RegexError::Worker);
                    }
                    next_min = range.end + usize::from(range.is_empty());
                    batch.push(range);
                }
                verified
                    .try_reserve(count)
                    .map_err(|_| RegexError::Resource)?;
                verified.append(&mut batch);
            }
            wire::COUNT => {
                let bytes = frame
                    .as_slice()
                    .try_into()
                    .map_err(|_| RegexError::Worker)?;
                let observed = u64::from_le_bytes(bytes);
                if observed == verified.len() as u64 {
                    return Ok(false);
                }
                if verified.len() == limit && observed == verified.len() as u64 + 1 {
                    return Ok(true);
                }
                return Err(RegexError::Worker);
            }
            _ => return Err(RegexError::Worker),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(tag: u8, payload: &[u8]) -> Vec<u8> {
        let mut encoded = Vec::new();
        wire::frame(&mut encoded, tag, payload).unwrap();
        encoded
    }

    fn batch(ranges: impl IntoIterator<Item = Range<usize>>) -> Vec<u8> {
        let mut bytes = Vec::new();
        for range in ranges {
            wire::push_range(&mut bytes, Some(range));
        }
        frame(wire::BATCH, &bytes)
    }

    #[test]
    fn interrupted_worker_preserves_only_fully_validated_batches() {
        let subject = Rope::from_str("猫x鱼!");
        let first = batch([0..3, 3..4]);
        let mut truncated = batch([4..4, 7..8]);
        truncated.pop();
        let timeout = frame(wire::ERROR, &wire::json(&RegexError::Timeout).unwrap());
        for (suffix, limit, expected) in [
            (timeout, 4, RegexError::Timeout),
            (Vec::new(), 4, RegexError::Worker),
            (truncated, 4, RegexError::Worker),
            (batch([4..4, 5..7]), 4, RegexError::Worker), // Mid-scalar.
            (batch([4..7, 4..8]), 4, RegexError::Worker), // Out of order.
            (batch([4..7, 7..8]), 3, RegexError::Worker), // Batch exceeds quota.
            (
                frame(wire::COUNT, &1u64.to_le_bytes()),
                4,
                RegexError::Worker,
            ),
        ] {
            let mut wire_bytes = first.clone();
            wire_bytes.extend(suffix);
            let mut verified = Vec::new();
            let outcome = read_prefix(
                &mut wire_bytes.as_slice(),
                &subject,
                limit,
                &mut verified,
                &|| Ok(()),
            );
            assert_eq!(outcome, Err(expected));
            assert_eq!(verified, [0..3, 3..4]);
        }
    }
}
