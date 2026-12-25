//! Fixed synthetic cases captured from the legacy Python cleanup implementation.
//! Contains no user history or microphone data. Regeneration seed: 283901.
use serde_json::Value;

#[test]
fn cleanup_matches_legacy_oracle() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("data/cleanup_oracle.json"))
        .expect("synthetic oracle fixture is valid JSON");
    for (i, case) in cases.iter().enumerate() {
        let actual = herro_core::cleanup::clean(
            case["text"].as_str().expect("text"),
            &case["entries"],
            case["fillers"].as_bool().expect("fillers"),
            case["speech"].as_f64(),
        );
        assert_eq!(
            actual,
            case["expected"].as_str().expect("expected"),
            "case {i}: {case}"
        );
    }
}
