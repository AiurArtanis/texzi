use super::*;
impl NativeView {
    pub(crate) fn transpose_source_blocks(
        &self,
        revision: u64,
        epoch: u64,
        moving: Range<usize>,
        neighbor: Range<usize>,
    ) -> Result<ExternalUpdate, String> {
        self.move_source_block(
            revision,
            epoch,
            doc::SourceSwap::reindent(moving, neighbor, &[], 0).map_err(err)?,
        )
    }
    pub(crate) fn move_source_block(
        &self,
        revision: u64,
        epoch: u64,
        plan: doc::SourceSwap,
    ) -> Result<ExternalUpdate, String> {
        if self.is_composing() {
            return Err("请先完成或取消中文组合".into());
        }
        let mut store = self.owner.store.borrow_mut();
        let spaces = self.heading_spaces_in(&store, revision);
        let receipt = store
            .move_source_block(self.view, doc::Revision(revision), epoch, plan)
            .map_err(err)?;
        if receipt.changed && !spaces.is_empty() {
            self.record_spaces_at(
                &store,
                &receipt.snapshot,
                &spaces.after_block_move(&receipt),
            );
        }
        self.update(&store, receipt)
    }
}
