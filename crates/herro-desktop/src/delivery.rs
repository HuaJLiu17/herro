//! Cancellable destination validation and text fitting off the coordinator.
//!
//! This helper never inserts text or consumes a session's delivery permission.
//! The coordinator must recheck its live Gate before committing a prepared
//! result. Native requests share the cancellation token, including queued caret
//! movement, so cancellation is not merely checked after a side effect occurs.

use crate::windows::{clipboard::ClipboardService, target::Targeter};
use herro_core::context;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub struct Input {
    pub text: String,
    pub target: Value,
    pub stop_window: u64,
    pub stop_context: Value,
    pub keep: Vec<String>,
    pub trailing: bool,
    pub match_context: bool,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug)]
pub struct Prepared {
    pub text: String,
    pub expected_hwnd: u64,
}

type TargetDispatch<'a> = dyn FnMut(&str, &Value, Arc<AtomicBool>) -> Result<Value, String> + 'a;

fn protected(identity: &Value) -> bool {
    identity["protected"].as_bool().unwrap_or(false)
}

fn focus(identity: &Value) -> Result<Option<&Vec<Value>>, ()> {
    match identity.get("focus_id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(ids)) if ids.is_empty() => Ok(None),
        Some(Value::Array(ids)) if ids.iter().all(|id| id.as_i64().is_some()) => Ok(Some(ids)),
        _ => Err(()),
    }
}

/// Compare a frozen identity with a current metadata-only snapshot.
///
/// Window-only fallback is allowed when neither snapshot has a UIA identity.
/// A known field becoming unknown, or an unknown field becoming known, is a
/// change rather than permission to fall back to the whole window.
pub fn same_identity(expected: &Value, actual: &Value) -> bool {
    let window = expected["hwnd"].as_u64().unwrap_or(0);
    if window == 0
        || actual["hwnd"].as_u64() != Some(window)
        || protected(expected)
        || protected(actual)
    {
        return false;
    }
    let (Ok(expected_focus), Ok(actual_focus)) = (focus(expected), focus(actual)) else {
        return false;
    };
    if expected_focus != actual_focus {
        return false;
    }
    match (
        expected["app"].as_str().filter(|app| !app.is_empty()),
        actual["app"].as_str().filter(|app| !app.is_empty()),
    ) {
        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
        _ => true,
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("Dictation was cancelled before input".to_owned())
    } else {
        Ok(())
    }
}

fn settle_caret(cancel: &AtomicBool) -> Result<(), String> {
    // Retain the existing controller's delay between Ctrl+End and context
    // reading. SendInput completion does not mean the target has handled it.
    let deadline = Instant::now() + Duration::from_millis(60);
    loop {
        check_cancel(cancel)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

fn validate_stop(input: &Input, actual: &Value) -> Result<(), String> {
    if input.stop_window == 0
        || input.stop_context["hwnd"].as_u64() != Some(input.stop_window)
        || !same_identity(&input.stop_context, actual)
    {
        return Err("Focus changed after recording; review before pasting".to_owned());
    }
    Ok(())
}

fn destination_window(identity: &Value) -> Result<u64, String> {
    if protected(identity) {
        return Err("Protected field; text kept for review".to_owned());
    }
    identity["hwnd"]
        .as_u64()
        .filter(|window| *window != 0)
        .ok_or_else(|| "Could not verify the destination".to_owned())
}

/// Validate the stopped destination, activate the selected pointer target if
/// needed, fit text to the resulting caret, and return a result for commitment.
pub fn prepare(
    input: Input,
    targeter: Arc<Targeter>,
    clipboard: Arc<ClipboardService>,
) -> Result<Prepared, String> {
    prepare_with(
        input,
        |method, args, cancelled| targeter.dispatch_with_cancel(method, args, cancelled),
        |window, cancelled| clipboard.caret_to_end_guarded(window, cancelled),
    )
}

fn prepare_with(
    input: Input,
    mut dispatch: impl FnMut(&str, &Value, Arc<AtomicBool>) -> Result<Value, String>,
    mut caret_to_end: impl FnMut(u64, Arc<AtomicBool>) -> Result<(), String>,
) -> Result<Prepared, String> {
    let call = |method: &str, args: &Value, dispatch: &mut TargetDispatch<'_>| {
        check_cancel(&input.cancel)?;
        let result = dispatch(method, args, Arc::clone(&input.cancel));
        check_cancel(&input.cancel)?;
        result
    };

    check_cancel(&input.cancel)?;
    let before = call("identity", &json!({}), &mut dispatch)?;
    validate_stop(&input, &before)?;
    let mut fresh = before;

    if !input.target.is_null() {
        let target_window = input.target["hwnd"]
            .as_u64()
            .filter(|window| *window != 0)
            .ok_or_else(|| "The selected destination has no valid window".to_owned())?;
        let movement = call("activate", &json!({"target": input.target}), &mut dispatch)?;
        let movement = movement
            .as_str()
            .ok_or_else(|| "Target activation returned an invalid result".to_owned())?;
        if !matches!(movement, "" | "window" | "field") {
            return Err("Target activation returned an unknown result".to_owned());
        }
        fresh = call("identity", &json!({}), &mut dispatch)?;
        if destination_window(&fresh)? != target_window {
            return Err("Target activation was not confirmed".to_owned());
        }
        if !call(
            "target_matches",
            &json!({"target": input.target}),
            &mut dispatch,
        )?
        .as_bool()
        .unwrap_or(false)
        {
            return Err("The selected text field could not be confirmed".to_owned());
        }

        if input.target["keep_focus"].as_bool().unwrap_or(false)
            && !same_identity(&input.stop_context, &fresh)
        {
            return Err("The focused field changed before fitting text".to_owned());
        }
        if movement == "field" {
            // Newly focused fields may have a full-field selection. Collapse
            // that selection before reading context or committing text.
            check_cancel(&input.cancel)?;
            caret_to_end(target_window, Arc::clone(&input.cancel))?;
            settle_caret(&input.cancel)?;
            let after_caret = call("identity", &json!({}), &mut dispatch)?;
            if !same_identity(&fresh, &after_caret) {
                return Err("Destination changed during caret movement".to_owned());
            }
            fresh = after_caret;
        }
    }

    let expected_hwnd = destination_window(&fresh)?;
    let fitted = if input.match_context {
        let result = call(
            "prepare",
            &json!({"text": input.text, "trailing_space": input.trailing, "keep": input.keep}),
            &mut dispatch,
        );
        // Fitting is read-only. A normal provider error can use the retained
        // no-context behavior, but timeout/cancellation must never be hidden
        // by that fallback. Final identity is still checked in both cases.
        check_cancel(&input.cancel)?;
        result
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| context::fit(&input.text, None, input.trailing, &[], &[]))
    } else {
        context::fit(&input.text, None, input.trailing, &[], &[])
    };

    let final_identity = call("identity", &json!({}), &mut dispatch)?;
    if !same_identity(&fresh, &final_identity) {
        return Err("Destination changed while fitting text; review before pasting".to_owned());
    }
    check_cancel(&input.cancel)?;
    Ok(Prepared {
        text: fitted,
        expected_hwnd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn identity(window: u64, ids: &[i32]) -> Value {
        json!({"hwnd":window,"focus_id":ids,"protected":false,"app":"notepad"})
    }

    fn input() -> Input {
        Input {
            text: "Hello.".to_owned(),
            target: Value::Null,
            stop_window: 7,
            stop_context: identity(7, &[1, 2]),
            keep: vec!["Jév".to_owned()],
            trailing: false,
            match_context: true,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn strict_identity_preserves_window_fallback_but_rejects_new_or_lost_fields() {
        assert!(same_identity(&identity(7, &[]), &identity(7, &[])));
        assert!(same_identity(&identity(7, &[1]), &identity(7, &[1])));
        assert!(!same_identity(&identity(0, &[]), &identity(0, &[])));
        assert!(!same_identity(&identity(7, &[1]), &identity(8, &[1])));
        assert!(!same_identity(&identity(7, &[1]), &identity(7, &[2])));
        assert!(!same_identity(&identity(7, &[1]), &identity(7, &[])));
        assert!(!same_identity(&identity(7, &[]), &identity(7, &[1])));
        assert!(!same_identity(&json!({}), &json!({})));
    }

    #[test]
    fn protection_malformed_ids_and_conflicting_process_names_are_rejected() {
        let safe = identity(7, &[1]);
        let mut protected = safe.clone();
        protected["protected"] = json!(true);
        assert!(!same_identity(&safe, &protected));
        assert!(!same_identity(&protected, &safe));
        let mut invalid = safe.clone();
        invalid["focus_id"] = json!(["unknown"]);
        assert!(!same_identity(&safe, &invalid));
        assert!(!same_identity(&invalid, &invalid));
        let mut changed = safe.clone();
        changed["app"] = json!("unrelated-app");
        assert!(!same_identity(&safe, &changed));
        changed["app"] = json!("NOTEPAD");
        assert!(same_identity(&safe, &changed));
    }

    #[test]
    fn an_already_cancelled_delivery_makes_no_native_requests() {
        let request = input();
        request.cancel.store(true, Ordering::Release);
        let result = prepare_with(
            request,
            |_, _, _| panic!("cancelled preparation must not query the desktop"),
            |_, _| panic!("cancelled preparation must not move the caret"),
        );
        assert!(result.unwrap_err().contains("cancelled"));
    }

    #[test]
    fn caret_settling_honors_cancellation_without_waiting_for_a_provider() {
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            signal.store(true, Ordering::Release);
        });
        assert!(settle_caret(&cancel).unwrap_err().contains("cancelled"));
        setter.join().unwrap();
    }

    #[test]
    fn cancellation_during_a_request_prevents_all_later_requests() {
        let request = input();
        let mut calls = 0;
        let result = prepare_with(
            request,
            |method, _, cancel| {
                calls += 1;
                assert_eq!(method, "identity");
                cancel.store(true, Ordering::Release);
                Ok(identity(7, &[1, 2]))
            },
            |_, _| panic!("cancelled preparation must not move the caret"),
        );
        assert_eq!(calls, 1);
        assert!(result.unwrap_err().contains("cancelled"));
    }

    #[test]
    fn stop_identity_mismatch_never_activates_a_target_or_reads_field_text() {
        let mut request = input();
        request.target = json!({"hwnd":9,"text_field":{"rect":[0,0,10,10]}});
        let mut calls = Vec::new();
        let result = prepare_with(
            request,
            |method, _, _| {
                calls.push(method.to_owned());
                Ok(identity(8, &[1, 2]))
            },
            |_, _| panic!("unverified stop field must not receive input"),
        );
        assert_eq!(calls, vec!["identity"]);
        assert!(result.unwrap_err().contains("Focus changed"));
    }

    #[test]
    fn failed_field_confirmation_cannot_fall_back_to_another_field_in_that_window() {
        let mut request = input();
        request.target = json!({"hwnd":9,"text_field":{"rect":[0,0,10,10]}});
        let mut steps = VecDeque::from([
            ("identity", identity(7, &[1, 2])),
            ("activate", json!("window")),
            ("identity", identity(9, &[3])),
            ("target_matches", json!(false)),
        ]);
        let result = prepare_with(
            request,
            |method, _, _| {
                let (expected, answer) = steps.pop_front().unwrap();
                assert_eq!(method, expected);
                Ok(answer)
            },
            |_, _| panic!("an unconfirmed field must not receive caret movement"),
        );
        assert!(steps.is_empty());
        assert!(result.unwrap_err().contains("could not be confirmed"));
    }

    #[test]
    fn newly_focused_field_collapses_selection_before_fitting_then_checks_identity() {
        let mut request = input();
        request.target = json!({"hwnd":9,"text_field":{"rect":[0,0,10,10]}});
        let mut steps = VecDeque::from([
            ("identity", identity(7, &[1, 2])),
            ("activate", json!("field")),
            ("identity", identity(9, &[3])),
            ("target_matches", json!(true)),
            ("identity", identity(9, &[3])),
            ("prepare", json!("hello")),
            ("identity", identity(9, &[3])),
        ]);
        let caret_moved = AtomicBool::new(false);
        let result = prepare_with(
            request,
            |method, args, _| {
                let (expected, answer) = steps.pop_front().unwrap();
                assert_eq!(method, expected);
                if method == "prepare" {
                    assert!(caret_moved.load(Ordering::Acquire));
                    assert_eq!(args["keep"], json!(["Jév"]));
                }
                Ok(answer)
            },
            |window, cancel| {
                assert_eq!(window, 9);
                assert!(!cancel.load(Ordering::Acquire));
                caret_moved.store(true, Ordering::Release);
                Ok(())
            },
        )
        .unwrap();
        assert!(steps.is_empty());
        assert_eq!(result.text, "hello");
        assert_eq!(result.expected_hwnd, 9);
    }

    #[test]
    fn a_read_only_fitting_error_can_fall_back_but_not_hide_cancellation() {
        for cancelled in [false, true] {
            let request = input();
            let mut calls = 0;
            let result = prepare_with(
                request,
                |method, _, cancel| {
                    calls += 1;
                    if method == "prepare" {
                        cancel.store(cancelled, Ordering::Release);
                        Err("provider text pattern unavailable".to_owned())
                    } else {
                        assert_eq!(method, "identity");
                        Ok(identity(7, &[1, 2]))
                    }
                },
                |_, _| panic!("current-field fallback must not move the caret"),
            );
            if cancelled {
                assert!(result.unwrap_err().contains("cancelled"));
                assert_eq!(calls, 2);
            } else {
                assert_eq!(result.unwrap().text, "Hello.");
                assert_eq!(calls, 3);
            }
        }
    }

    #[test]
    fn final_focus_change_rejects_prepared_text_before_commit() {
        let request = input();
        let mut steps = VecDeque::from([
            ("identity", identity(7, &[1, 2])),
            ("prepare", json!("hello")),
            ("identity", identity(7, &[99])),
        ]);
        let result = prepare_with(
            request,
            |method, _, _| {
                let (expected, answer) = steps.pop_front().unwrap();
                assert_eq!(method, expected);
                Ok(answer)
            },
            |_, _| panic!("current-field delivery must not move the caret"),
        );
        assert!(result.unwrap_err().contains("Destination changed"));
    }
}
