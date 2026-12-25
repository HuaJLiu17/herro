//! Synthetic traces captured from the unchanged Python HostListener.
//! Seed 913102; no real hooks were installed and no private profile was read.
use herro_core::hotkey::{HookEvent, Hotkey, HotkeyState};
use serde_json::{Value, json};

#[test]
fn shortcut_traces_match_python_reference() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/hotkey_reference.json")).unwrap();
    assert_eq!(cases.len(), 24);
    for (index, case) in cases.iter().enumerate() {
        let mut state = HotkeyState::new(Hotkey::parse(case["spec"].as_str().unwrap()).unwrap());
        for (step_index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let actual = match step["cmd"].as_str().unwrap_or("handle") {
                "capture" => {
                    state.capture();
                    Value::Null
                }
                "cancel_capture" => {
                    state.cancel_capture();
                    Value::Null
                }
                "reset" => {
                    state.reset();
                    Value::Null
                }
                "enabled" => {
                    state.enabled = step["value"].as_bool().unwrap();
                    Value::Null
                }
                "set" => {
                    state.set_hotkey(Hotkey::parse(step["spec"].as_str().unwrap()).unwrap());
                    Value::Null
                }
                "handle" => {
                    let handled = state.handle(
                        step["msg"].as_u64().unwrap() as u32,
                        step["vk"].as_u64().unwrap() as u16,
                        step["scan"].as_u64().unwrap_or(0) as u32,
                        step["now"].as_f64().unwrap(),
                    );
                    let events: Vec<_> = handled
                        .events
                        .into_iter()
                        .map(|event| match event {
                            HookEvent::Start => json!({"ev":"start"}),
                            HookEvent::Stop => json!({"ev":"stop"}),
                            HookEvent::Cancel { quiet } => json!({"ev":"cancel","quiet":quiet}),
                            HookEvent::Lock => json!({"ev":"lock"}),
                            HookEvent::Held { value } => json!({"ev":"held","value":value}),
                            HookEvent::Capture { keys, done } => {
                                json!({"ev":"capture","keys":keys,"done":done})
                            }
                        })
                        .collect();
                    json!({"suppress":handled.suppress,"events":events})
                }
                other => panic!("unknown fixture action {other}"),
            };
            assert_eq!(
                actual, case["expected"][step_index],
                "trace {index}, step {step_index}: {step}"
            );
        }
    }
}
