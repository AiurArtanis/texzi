use super::*;

impl Block {
    pub(super) fn source_byte(&self, projection: &Projection, position: usize) -> Option<usize> {
        let source = &projection.source;
        if position == 0 {
            return Some(self.source.start);
        }
        if position == self.node.node_size() {
            return Some(self.source.end);
        }
        self.text_map
            .source_positions(position)
            .last()
            .copied()
            .or_else(|| {
                list_items::empty_positions(projection, self)
                    .into_iter()
                    .chain(table_rows::empty_positions(self, source))
                    .find_map(|(at, byte)| (at == position).then_some(byte))
            })
            .or_else(|| {
                (self.node.content().size() == 0 && position == 1)
                    .then(|| empty_position(self, source))
                    .flatten()
            })
    }
}

impl Projection {
    /// The collector supplies a bounded list of starts in document order.
    /// Continue from the previous hit's block rather than restarting at the top.
    pub(crate) fn sidebar_source_positions(&self, positions: &[usize]) -> Vec<Option<usize>> {
        let mut blocks = self.blocks.iter().peekable();
        let mut base = 0;
        positions
            .iter()
            .map(|&pos| {
                while let Some(block) = blocks.peek() {
                    let end = base + block.node.node_size();
                    if pos <= end {
                        return block.source_byte(self, pos.checked_sub(base)?);
                    }
                    base = end;
                    blocks.next();
                }
                None
            })
            .collect()
    }
}
