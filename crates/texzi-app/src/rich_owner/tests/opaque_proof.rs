//! #305. An empty protection set belongs to one verified projection.
use super::*;

fn proved(owner: &RichOwner) -> bool {
    owner.projection.borrow().opaque_free.get().is_some()
}

fn type_in_word(owner: &RichOwner) {
    select(owner, 3);
    let mut tr = owner.session.state().tr();
    tr.insert_text("X", None, None);
    tr.set_origin(TransactionOrigin::Input);
    owner.session.dispatch(tr).unwrap();
    assert!(owner.status.get().is_empty(), "{}", owner.status.get());
}

fn reject_raw_change(owner: &RichOwner, source: &NativeView) {
    let at = {
        let p = owner.projection.borrow();
        p.rich_position(p.source.find("alpha").unwrap()).unwrap()
    };
    select(owner, at);
    let before = (audit(source), audit(&owner.native));
    let mut tr = owner.session.state().tr();
    tr.insert_text("Z", Some(at), Some(at + 1));
    owner.session.dispatch(tr).unwrap();
    assert!(owner.status.get().contains("编辑源码"));
    assert!(!proved(owner));
    assert_eq!((audit(source), audit(&owner.native)), before);
}

#[test]
fn opaque_proof_follows_only_the_local_paragraph_edit() {
    run(|| {
        let source = NativeView::fixture("word\n\nnext");
        let active = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
        let peer = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
        active.activate().unwrap();
        peer.activate().unwrap();
        select(&peer, 8);
        assert!(proved(&peer));
        type_in_word(&active);
        assert_eq!(bytes(&source), b"woXrd\n\nnext");
        assert!(proved(&active));
        assert!(!proved(&peer));
        assert_eq!(peer.projection.borrow().source, "woXrd\n\nnext");
        active.history(true);
        assert_eq!(bytes(&source), b"word\n\nnext");
        assert!(!proved(&active));
        active.history(false);
        assert_eq!(bytes(&source), b"woXrd\n\nnext");
        assert!(!proved(&active));

        let foreign = NativeView::fixture("word\n\n<custom>alpha</custom>");
        let other = RichOwner::new(foreign.sibling().unwrap(), signal(String::new())).unwrap();
        other.activate().unwrap();
        type_in_word(&other);
        assert_eq!(bytes(&foreign), b"woXrd\n\n<custom>alpha</custom>");
        reject_raw_change(&other, &foreign);
    });
}

#[test]
fn new_opaque_neighbor_from_source_is_protected_through_history() {
    run(|| {
        let source = NativeView::fixture("word\r\n\r\nnext");
        let other = source.sibling_source().unwrap();
        let owner = RichOwner::new(source.sibling().unwrap(), signal(String::new())).unwrap();
        owner.activate().unwrap();
        type_in_word(&owner);
        assert!(proved(&owner));
        assert_eq!(bytes(&source), b"woXrd\r\n\r\nnext");
        let before = other.snapshot().unwrap();
        batch(|| {
            other
                .edit(
                    before.revision,
                    before.view_epoch,
                    vec![(7..11, "<custom>alpha</custom>".into())],
                    ExternalSelections {
                        primary: 0,
                        ranges: vec![(7, 7)],
                    },
                    ExternalEditKind::Other,
                )
                .unwrap();
            other.notify();
        });
        let changed = b"woXrd\r\n\r\n<custom>alpha</custom>";
        assert_eq!(bytes(&source), changed);
        reject_raw_change(&owner, &source);
        other.undo_redo(true).unwrap();
        assert_eq!(bytes(&source), b"woXrd\r\n\r\nnext");
        select(&owner, 3);
        assert!(proved(&owner));
        other.undo_redo(false).unwrap();
        assert_eq!(bytes(&source), changed);
        reject_raw_change(&owner, &source);
    });
}
