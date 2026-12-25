//! Synthetic results generated from the unchanged Python implementations.
use herro_core::{app_context, fidelity, writing};
use serde_json::{Value, json};

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

#[test]
fn writing_and_detail_checks_match_python_reference_cases() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/writing_reference.json")).unwrap();
    assert!(cases.len() >= 100);
    for (index, case) in cases.iter().enumerate() {
        let args = &case["args"];
        let actual = match string(case, "op") {
            "classify" => {
                let (site, category) = app_context::classify(
                    string(args, "app"),
                    string(args, "title"),
                    string(args, "address"),
                );
                json!([site, category])
            }
            "scope" => json!(app_context::vocabulary_scope(args)),
            "style" => json!(writing::style_for(
                &args["settings"],
                string(args, "app"),
                string(args, "title"),
                string(args, "site"),
                string(args, "category")
            )),
            "spoken" => json!(writing::spoken_format(string(args, "text"))),
            "safe" => json!(writing::safe_dictation(
                string(args, "source"),
                string(args, "candidate")
            )),
            "detail" => {
                let vocabulary: Vec<String> = args["vocabulary"]
                    .as_array()
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                json!(fidelity::detail_problem(
                    string(args, "source"),
                    string(args, "candidate"),
                    args["corrections"].as_bool().unwrap_or(false),
                    &vocabulary
                ))
            }
            "substantial" => json!(fidelity::substantial_edit(
                string(args, "source"),
                string(args, "candidate")
            )),
            "name" => json!(fidelity::contextual_name_only(
                string(args, "source"),
                string(args, "candidate"),
                string(args, "reference")
            )),
            "process" => writing::process(
                string(args, "raw"),
                &args["settings"],
                &args["entries"],
                &args["snippets"],
                &args["context"],
                args["speech"].as_f64(),
            )
            .unwrap(),
            "words" => json!(fidelity::words(string(args, "text"))),
            "ratio" => json!(fidelity::string_ratio(
                string(args, "source"),
                string(args, "candidate")
            )),
            "prompt" => json!(writing::prompt_data(args)),
            op => panic!("unknown fixture operation {op}"),
        };
        assert_eq!(actual, case["expected"], "reference case {index}: {case}");
    }
}
