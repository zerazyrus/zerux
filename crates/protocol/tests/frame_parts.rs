//! `frames::split` cuts exactly where the UI's `splitSocketFrame` does. `frame-parts.json` holds
//! the TypeScript function's output; regenerate it from
//! `ui/packages/shared/src/socketFrameParts.ts` if that file changes.

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    part_bytes: usize,
    input: String,
    parts: Vec<String>,
}

#[test]
fn matches_the_typescript_splitter() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("frame-parts.json")).unwrap();
    for case in cases {
        let parts = zerux_protocol::frames::split(case.input.clone(), case.part_bytes);
        assert_eq!(parts, case.parts, "{} bytes: {:?}", case.part_bytes, case.input);
    }
}
