#[test]
fn mounted_breaks_keep_authored_bytes_and_selection_through_history() {
    let cases: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("text_breaks/cases.json")).unwrap();
    for case in &cases {
        if case["originalDisk"].is_string() {
            crate::quiet_input_tests::run_case(case, "mixed");
        } else {
            for eol in ["\n", "\r\n"] {
                crate::quiet_input_tests::run_case(case, eol);
            }
        }
    }
}
