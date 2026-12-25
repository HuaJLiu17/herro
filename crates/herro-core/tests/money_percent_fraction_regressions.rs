use herro_core::writing::process;
use serde_json::json;

fn render(input: &str) -> String {
    process(input, &json!({}), &json!([]), &json!([]), &json!({}), None).unwrap()["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn requested_money_percent_and_fraction_output() {
    for (input, expected) in [
        ("twelve dollars and fifty cents", "$12.50"),
        ("twelve dollars and five cents", "$12.05"),
        ("twelve dollars and zero cents", "$12.00"),
        ("twelve dollars", "$12"),
        ("fifty cents", "$0.50"),
        ("one cent", "$0.01"),
        ("five bucks", "$5"),
        ("one point two five dollars", "$1.25"),
        ("minus twelve dollars and fifty cents", "-$12.50"),
        ("twenty-five percent", "25%"),
        ("twenty-five per cent", "25%"),
        ("point five percent", "0.5%"),
        ("twelve point fifty percent", "12.50%"),
        ("one out of four", "1/4"),
        ("two out of four", "2/4"),
        ("zero out of four", "0/4"),
        ("1 out of four", "1/4"),
        ("twenty-five out of one hundred", "25/100"),
        (
            "Pay twelve dollars and fifty cents, with twenty-five percent off.",
            "Pay $12.50, with 25% off.",
        ),
        ("one out of four is twenty-five percent", "1/4 is 25%"),
    ] {
        assert_eq!(render(input), expected, "{input}");
    }
}

#[test]
fn exact_values_and_verbatim_stay_intact() {
    for input in [
        "$12.50",
        "25%",
        "1/4",
        "https://example.com/one/out/of/four",
        "Email twelve.dollars@example.com.",
    ] {
        assert_eq!(render(input), input);
    }
    let input = "twelve dollars and fifty cents; twenty-five percent; one out of four";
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
    let snippets = json!([{"trigger":"my amount","text":"twelve dollars and fifty cents"}]);
    assert_eq!(
        process(
            "my amount",
            &json!({}),
            &json!([]),
            &snippets,
            &json!({}),
            None
        )
        .unwrap()["text"],
        "twelve dollars and fifty cents"
    );
}

#[test]
fn invalid_fraction_and_cents_are_not_partially_rewritten() {
    for input in [
        "Use one out of zero.",
        "Use twelve dollars and one hundred fifty cents.",
    ] {
        assert_eq!(render(input), input, "{input}");
    }
}
