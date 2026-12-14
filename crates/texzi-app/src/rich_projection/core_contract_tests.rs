use super::{Projection, list_items, manager};
use serde_json::json;

#[test]
fn entity_spellings_preserve_authored_bytes_history_and_reopen() {
    for (spelling, byte) in [("&amp;", 6), ("&#38;", 6), (r"\&", 3)] {
        let paragraph = format!("A{spelling}B");
        assert_eq!(&paragraph[byte..], "B");
        for duplicate in [false, true] {
            let prefix = if duplicate {
                format!("{paragraph}\n\n")
            } else {
                String::new()
            };
            for reverse in [false, true] {
                let case = json!({
                    "id":format!("core-entity-{byte}-{duplicate}-{reverse}"),
                    "source":format!("{prefix}A{spelling}‹B›"),
                    "final":format!("{prefix}A{spelling}C"),
                    "bom":duplicate, "reverseSelection":reverse, "requiresEdit":true,
                    "steps":[{"text":"C","ownUndo":true,"path":"doc/paragraph"}],
                });
                for eol in ["\n", "\r\n"] {
                    crate::quiet_input_tests::run_case(&case, eol);
                }
            }
        }
    }
}

#[test]
fn repeated_empty_list_queries_measure_actual_gfm_input() {
    let source = "ordinary text\n\n- first\n- \n\n".to_owned() + &"next paragraph\n\n".repeat(256);
    let empty = source.find("- \n").unwrap() + 2;
    let projection = Projection::parse(manager().schema(), source.clone()).unwrap();
    for (label, byte) in [("ordinary", 3), ("empty", empty)] {
        list_items::ITEM_SOURCE_INPUT.set((0, 0));
        let pos = projection.rich_position(byte).expect("mapped query");
        for _ in 1..8 {
            assert_eq!(projection.rich_position(byte), Some(pos));
        }
        let (calls, bytes) = list_items::ITEM_SOURCE_INPUT.get();
        eprintln!(
            "QUERY_WORK subject={label} requests=8 source_bytes={} calls={calls} parsed_bytes={bytes} rich={pos}",
            source.len()
        );
        if label == "ordinary" {
            assert_eq!((calls, bytes), (0, 0));
        } else {
            assert_eq!((calls, bytes), (1, source.len()));
        }
    }
}
