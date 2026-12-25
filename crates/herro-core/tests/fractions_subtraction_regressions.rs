use herro_core::writing::{process, safe_dictation};
use serde_json::json;

fn render(input: &str) -> String {
    process(input, &json!({}), &json!([]), &json!([]), &json!({}), None).unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn spoken_fraction_names() {
    for (input, expected) in [
        ("one fourth", "1/4"),
        ("one quarter", "1/4"),
        ("three fourths", "3/4"),
        ("three quarters", "3/4"),
        ("one half", "1/2"),
        ("a half", "1/2"),
        ("two thirds", "2/3"),
        ("two fifths", "2/5"),
        ("seven tenths", "7/10"),
        ("3 fourths", "3/4"),
        ("one out of four", "1/4"),
        ("Wait one second.", "Wait 1 second."),
        ("Wait two seconds.", "Wait 2 seconds."),
        ("The fourth task.", "The fourth task."),
        ("May fourth", "May fourth"),
    ] {
        assert_eq!(render(input), expected, "{input}");
    }
}

#[test]
fn binary_minus_and_unary_signs() {
    for (input, expected) in [
        ("thirteen minus fifty", "13 - 50"),
        ("13 minus 50", "13 - 50"),
        ("1 plus 1", "1 + 1"),
        ("1 divided by 1", "1 / 1"),
        ("1 multiplied by 1", "1 x 1"),
        ("one plus one", "1 + 1"),
        ("one divided by four", "1 / 4"),
        ("two multiplied by three", "2 x 3"),
        ("one divided by zero", "1 / 0"),
        ("13 -50", "13 - 50"),
        ("13 - 50", "13 - 50"),
        ("minus fifty", "-50"),
        ("negative fifty", "-50"),
        ("thirteen minus negative fifty", "13 - -50"),
        ("thirteen point five minus two point five", "13.5 - 2.5"),
        ("one fourth minus one half", "1/4 - 1/2"),
        ("twelve dollars plus fifty cents", "$12 + $0.50"),
        ("-50", "-50"),
        ("5 * -2", "5 * -2"),
        ("212-555-0125", "212-555-0125"),
        ("2026-11-03", "2026-11-03"),
        ("13-50", "13-50"),
    ] {
        assert_eq!(render(input), expected, "{input}");
    }
}

#[test]
fn math_fidelity_and_verbatim() {
    for (source, candidate) in [
        ("thirteen minus fifty", "13 - 50"),
        ("13 -50", "13 - 50"),
        ("one fourth", "1/4"),
        ("1 plus 1", "1 + 1"),
        ("1 divided by 1", "1 / 1"),
        ("1 multiplied by 1", "1 x 1"),
        ("thirteen minus negative fifty", "13 - -50"),
    ] {
        assert!(safe_dictation(source, candidate), "{source} -> {candidate}");
    }
    for (source, candidate) in [
        ("13 - 50", "13 50"),
        ("13 - 50", "13 + 50"),
        ("13 - -50", "13 - 50"),
        ("-50", "50"),
        ("one fourth", "1/5"),
        ("1 + 1", "1 - 1"),
        ("1 x 1", "1 / 1"),
        ("13 - 50", "50 - 13"),
        ("1 + 2 x 3", "1 x 2 + 3"),
    ] {
        assert!(
            !safe_dictation(source, candidate),
            "{source} -> {candidate}"
        );
    }
    let input = "one fourth and thirteen minus fifty";
    assert_eq!(
        process(
            input,
            &json!({"writing_style":"verbatim"}),
            &json!([]),
            &json!([]),
            &json!({}),
            None
        )
        .unwrap()["text"],
        input
    );
}
