use herro_core::writing::process;
use serde_json::{Value, json};

fn render(input: &str, settings: Value, entries: Value, snippets: Value) -> String {
    process(input, &settings, &entries, &snippets, &json!({}), None).unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn requested_spoken_numbers_and_decimal_forms() {
    for (spoken, expected) in [
        ("one twenty-five", "125"),
        ("one twenty five", "125"),
        ("one hundred twenty five", "125"),
        ("one hundred and twenty-five", "125"),
        ("Thousand 50", "1050"),
        ("thousand fifty", "1050"),
        ("one thousand fifty", "1050"),
        ("twelve hundred", "1200"),
        ("two grand", "2000"),
        ("twenty twenty-seven", "2027"),
        ("one point two five", "1.25"),
        ("one dot twenty-five", "1.25"),
        ("point zero five", "0.05"),
        ("zero point zero zero five", "0.005"),
        ("twelve point fifty", "12.50"),
        ("1 point 25", "1.25"),
        ("Pay one hundred twenty-five dollars.", "Pay $125."),
        ("Set it to one point two five.", "Set it to 1.25."),
    ] {
        assert_eq!(
            render(spoken, json!({}), json!([]), json!([])),
            expected,
            "{spoken}"
        );
    }
}

#[test]
fn existing_numeric_and_literal_values_are_exact() {
    for input in [
        "Call 212-555-0125.",
        "Use 192.168.1.1 and version 1.2.5.",
        "Visit https://example.com/one/twenty-five?q=1.25",
        "Email one.twenty-five@example.com.",
        "The cost is $125.50.",
        "Meet at 1:25 PM on 11/03/2026.",
    ] {
        assert_eq!(render(input, json!({}), json!([]), json!([])), input);
    }
}

#[test]
fn verbatim_dictionary_and_snippet_contracts_remain_exact() {
    let input = "one twenty-five and point zero five";
    assert_eq!(
        render(
            input,
            json!({"writing_style":"verbatim"}),
            json!([]),
            json!([])
        ),
        input
    );
    let entries = json!([{"id":1,"word":"One Hundred","sounds_like":["our company"]}]);
    assert_eq!(
        render("our company", json!({}), entries, json!([])),
        "One Hundred"
    );
    let snippets = json!([{"trigger":"my amount","text":"one hundred and twenty-five"}]);
    assert_eq!(
        render("my amount", json!({}), json!([]), snippets),
        "one hundred and twenty-five"
    );
    let number_trigger = json!([{"trigger":"one hundred","text":"EXACT SNIPPET"}]);
    assert_eq!(
        render("one hundred", json!({}), json!([]), number_trigger),
        "EXACT SNIPPET"
    );
    let dot_alias = json!([{"id":2,"word":".","sounds_like":["dot"]}]);
    assert_eq!(
        render("one dot five", json!({}), dot_alias, json!([])),
        "1.5"
    );
}
