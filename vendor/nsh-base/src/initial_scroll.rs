use nsh_core::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum InitialScroll {
    Settled,
    AwaitingFeedback(Points),
    AwaitingLayout(Points),
}

impl InitialScroll {
    pub(crate) fn new(offset: Points) -> Self {
        if offset.0.is_finite() && offset > px(0.0) {
            Self::AwaitingFeedback(offset)
        } else {
            Self::Settled
        }
    }

    pub(crate) fn offset(self) -> Option<Points> {
        match self {
            Self::AwaitingFeedback(offset) | Self::AwaitingLayout(offset) => Some(offset),
            Self::Settled => None,
        }
    }

    pub(crate) fn feedback(state: Signal<Self>, viewport: Points) -> bool {
        let Some(offset) = state.get_untracked().offset() else {
            return true;
        };
        if viewport > px(0.0) {
            state.set(Self::Settled);
            true
        } else {
            state.set(Self::AwaitingLayout(offset));
            false
        }
    }

    pub(crate) fn layout(state: Signal<Self>, viewport: Points) -> Option<Points> {
        let Self::AwaitingLayout(offset) = state.get_untracked() else {
            return None;
        };
        if viewport <= px(0.0) {
            return None;
        }
        state.set(Self::AwaitingFeedback(offset));
        Some(offset)
    }
}
