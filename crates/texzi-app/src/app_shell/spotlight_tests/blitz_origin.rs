use super::{Harness,rich_origin::checked};
use crate::editor_owner::NativeView;
use nsh_base::{editor::{EditorApi,EditorPosition,EditorSelection, ExternalDocument},rich_editor::view::RichEditorApi};
use nsh_core::{EventKind,EventPayload};

fn rail(rich:bool) {
    let mut h=Harness::new();
    assert!(h.press("escape").consumed());
    h.pump_editor_layout=true;
    checked(&mut h, move |shell|{
        shell.add_with_mode(NativeView::fixture("左🧭右乙"), Some("blitz-origin.md".into()), Some(rich));
    });
    h.focus_request=None;
    checked(&mut h, |shell|shell.focus_active_page());
    let id=h.focus_request.expect("focused document");
    h.core.set_states(id,nsh_core::tailwind::state::FOCUSED);
    h.core.component_event(id,EventKind::Focus,&EventPayload::None);
    h.settle();
    checked(&mut h,move |shell|{
        let doc=shell.current().unwrap();
        assert_eq!(doc.editing_focus.get(),Some(rich));
        if rich{
            doc.rich_reference.api::<RichEditorApi>().unwrap().set_selection(8,8);
        }else{
            doc.reference.api::<EditorApi>().unwrap().set_selections(vec![EditorSelection::caret(EditorPosition::new(0,3))]);
        }
    });
    checked(&mut h,|shell|{
        let doc=shell.current().unwrap();
        let origin=doc.gate.selection_view().snapshot().unwrap();
        eprintln!("origin {:?} rev={} epoch={}",origin.selections.ranges,origin.revision,origin.view_epoch);
        assert_eq!(origin.selections.ranges,[(7,7)]);
        assert!(doc.gate.capture_focus_selection().is_some());
    });
    let button=*h.control_labels.iter().find(|(id,label)|label.as_str()=="闪写" && h.core.listens(**id,EventKind::Press)).expect("rail").0;
    assert!(h.core.component_event(button,EventKind::Press,&EventPayload::None));
    h.settle();
    assert!(h.control_labels.values().any(|l|l=="关闭闪写"));
    assert!(h.control_labels.values().any(|l|l=="回填"),"bound draft must offer explicit insertion");
}
#[test]
fn source_rail_blitz(){rail(false)}
#[test]
fn rich_rail_blitz(){rail(true)}
