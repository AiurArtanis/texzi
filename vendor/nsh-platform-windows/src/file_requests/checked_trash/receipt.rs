use std::cell::Cell;

#[derive(Default)]
pub(super) struct Receipt {
    checked_item: Cell<bool>,
    received_item: Cell<bool>,
}

impl Receipt {
    pub(super) fn accepts_source(&self, verified: bool) -> bool {
        if !verified || self.checked_item.get() {
            return false;
        }
        self.checked_item.set(true);
        true
    }

    pub(super) fn record(&self, success: bool, recycled_item: bool) {
        self.received_item
            .set(self.checked_item.get() && success && recycled_item);
    }

    pub(super) fn confirmed(&self, aborted: bool) -> bool {
        !aborted && self.received_item.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_must_still_be_the_one_confirmed_by_the_user() {
        let receipt = Receipt::default();
        assert!(!receipt.accepts_source(false));
        assert!(!receipt.confirmed(false));
        assert!(receipt.accepts_source(true));
        assert!(!receipt.accepts_source(true));
    }

    #[test]
    fn missing_recycle_item_or_cancelled_callback_does_not_report_success() {
        let receipt = Receipt::default();
        receipt.record(true, true);
        assert!(!receipt.confirmed(false));
        assert!(receipt.accepts_source(true));
        receipt.record(true, false);
        assert!(!receipt.confirmed(false));
        receipt.record(false, true);
        assert!(!receipt.confirmed(false));
        receipt.record(true, true);
        assert!(!receipt.confirmed(true));
        assert!(receipt.confirmed(false));
    }
}
