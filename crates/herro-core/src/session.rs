//! Session identity and the one-use permission to attempt automatic insertion.
//!
//! The coordinator owns this state. Workers may report session/generation IDs,
//! but only the coordinator may consume delivery permission. An OS input call
//! can have an uncertain outcome; consuming permission before that call prevents
//! an automatic retry from inserting the same dictation twice.

use std::collections::HashSet;

/// The coordinator's gate for automatic insertion.
///
/// Capture, inference, history and review have separate responsibilities. This
/// type only decides whether a particular result may attempt insertion. It does
/// not erase transcripts when their automatic insertion permission expires.
#[derive(Debug)]
pub struct Gate {
    current_session: u64,
    model_generation: u64,
    paused: bool,
    capturing: bool,
    delivered: HashSet<u64>,
    cancelled: HashSet<u64>,
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

impl Gate {
    /// Create an idle gate. Session zero means that no session has begun.
    pub fn new() -> Self {
        Self {
            current_session: 0,
            model_generation: 0,
            paused: false,
            capturing: false,
            delivered: HashSet::new(),
            cancelled: HashSet::new(),
        }
    }

    /// Begin a recording and revoke every older session's insertion eligibility.
    ///
    /// Failure leaves all state unchanged. The caller remains responsible for
    /// queue capacity and for opening the microphone before accepting a capture.
    pub fn begin(&mut self) -> Result<u64, String> {
        if self.paused {
            return Err("cannot begin dictation while Herro is paused".to_owned());
        }
        if self.capturing {
            return Err("cannot begin dictation while another capture is active".to_owned());
        }
        let next_session = self
            .current_session
            .checked_add(1)
            .ok_or_else(|| "dictation session counter exhausted; restart Herro".to_owned())?;

        self.current_session = next_session;
        self.capturing = true;
        // Older IDs can never become current again. Retaining their markers
        // would add unbounded bookkeeping without changing any decision.
        self.delivered.clear();
        self.cancelled.clear();
        Ok(next_session)
    }

    /// End the active capture, retaining its identity while inference finishes.
    pub fn stop(&mut self) -> Option<u64> {
        if !self.capturing {
            return None;
        }
        self.capturing = false;
        Some(self.current_session)
    }

    /// Revoke the current session even when its capture has already stopped.
    ///
    /// Repeated cancellation is harmless and reports no new cancellation.
    pub fn cancel(&mut self) -> Option<u64> {
        self.capturing = false;
        if self.current_session == 0 || !self.cancelled.insert(self.current_session) {
            return None;
        }
        Some(self.current_session)
    }

    /// Pausing cancels the current session. Resuming cannot revive that result.
    pub fn set_paused(&mut self, paused: bool) {
        if paused {
            self.cancel();
        }
        self.paused = paused;
    }

    /// Change the selected model generation with an explicit exhaustion error.
    ///
    /// This revokes the current result's insertion eligibility but does not
    /// claim that a live microphone has stopped. The coordinator must either
    /// stop/cancel that capture or wait for its release as appropriate.
    /// Failure leaves the gate unchanged.
    pub fn try_model_changed(&mut self) -> Result<u64, String> {
        let next_generation = self
            .model_generation
            .checked_add(1)
            .ok_or_else(|| "speech model generation counter exhausted; restart Herro".to_owned())?;
        self.model_generation = next_generation;
        if self.current_session != 0 {
            self.cancelled.insert(self.current_session);
        }
        Ok(next_generation)
    }

    /// Change the model generation when exhaustion is an application invariant.
    ///
    /// Production command handling should use [`Self::try_model_changed`] so a
    /// counter exhaustion can be displayed as an ordinary error.
    ///
    /// # Panics
    ///
    /// Panics with an explicit diagnostic after `u64::MAX` model changes.
    pub fn model_changed(&mut self) -> u64 {
        self.try_model_changed()
            .expect("speech model generation counter exhausted; restart Herro")
    }

    pub fn current_session(&self) -> u64 {
        self.current_session
    }

    pub fn model_generation(&self) -> u64 {
        self.model_generation
    }

    pub fn capturing(&self) -> bool {
        self.capturing
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Whether a completed result may attempt insertion at this moment.
    ///
    /// Time limits, target/focus validation, modifier release and current user
    /// settings are additional coordinator checks, not replaced by this gate.
    pub fn may_deliver(&self, id: u64, generation: u64) -> bool {
        id != 0
            && id == self.current_session
            && generation == self.model_generation
            && !self.paused
            && !self.capturing
            && !self.cancelled.contains(&id)
            && !self.delivered.contains(&id)
    }

    /// Consume automatic insertion permission before attempting any OS input.
    ///
    /// A failed or ambiguous input attempt is retained for review by the caller;
    /// it must not restore this permission for an automatic retry.
    pub fn consume_delivery(&mut self, id: u64, generation: u64) -> bool {
        if !self.may_deliver(id, generation) {
            return false;
        }
        self.delivered.insert(id);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Gate;

    #[test]
    fn an_idle_gate_cannot_deliver_an_invented_session() {
        let mut gate = Gate::new();
        assert!(!gate.may_deliver(0, 0));
        assert!(!gate.consume_delivery(0, 0));
        assert!(!gate.may_deliver(1, 0));
        assert_eq!(gate.stop(), None);
        assert_eq!(gate.cancel(), None);
    }

    #[test]
    fn stopped_capture_gets_only_one_input_attempt() {
        let mut gate = Gate::new();
        let id = gate.begin().unwrap();
        let generation = gate.model_generation();
        assert!(gate.capturing());
        assert!(!gate.may_deliver(id, generation));
        assert_eq!(gate.stop(), Some(id));
        assert!(!gate.capturing());
        assert!(gate.may_deliver(id, generation));
        assert!(gate.consume_delivery(id, generation));
        assert!(!gate.consume_delivery(id, generation));
        assert!(!gate.may_deliver(id, generation));
    }

    #[test]
    fn a_new_capture_rejects_a_late_result_from_the_previous_capture() {
        let mut gate = Gate::new();
        let a = gate.begin().unwrap();
        gate.stop();
        let b = gate.begin().unwrap();
        assert_ne!(a, b);
        assert!(!gate.consume_delivery(a, 0));
        assert!(!gate.consume_delivery(b, 0));
        gate.stop();
        assert!(!gate.consume_delivery(a, 0));
        assert!(gate.consume_delivery(b, 0));
        assert!(!gate.consume_delivery(a, 0));
    }

    #[test]
    fn cancellation_applies_after_recording_while_inference_is_still_running() {
        let mut gate = Gate::new();
        let id = gate.begin().unwrap();
        gate.stop();
        assert_eq!(gate.cancel(), Some(id));
        assert_eq!(gate.cancel(), None);
        assert!(!gate.may_deliver(id, 0));
        assert!(!gate.consume_delivery(id, 0));
    }

    #[test]
    fn cancelling_capture_does_not_prevent_a_new_session() {
        let mut gate = Gate::new();
        let old = gate.begin().unwrap();
        assert_eq!(gate.cancel(), Some(old));
        assert_eq!(gate.stop(), None);
        let next = gate.begin().unwrap();
        gate.stop();
        assert!(!gate.consume_delivery(old, 0));
        assert!(gate.consume_delivery(next, 0));
    }

    #[test]
    fn pausing_and_resuming_cannot_revive_a_pending_result() {
        let mut gate = Gate::new();
        let old = gate.begin().unwrap();
        gate.stop();
        gate.set_paused(true);
        assert!(gate.paused());
        assert!(gate.begin().is_err());
        gate.set_paused(false);
        assert!(!gate.may_deliver(old, 0));
        let next = gate.begin().unwrap();
        gate.stop();
        assert!(gate.consume_delivery(next, 0));
    }

    #[test]
    fn pausing_during_capture_cancels_it_and_preserves_the_pause() {
        let mut gate = Gate::new();
        let id = gate.begin().unwrap();
        gate.set_paused(true);
        assert!(!gate.capturing());
        assert_eq!(gate.stop(), None);
        assert!(!gate.may_deliver(id, 0));
        gate.set_paused(true);
        assert!(gate.paused());
    }

    #[test]
    fn changing_models_rejects_both_old_generation_and_relabelled_results() {
        let mut gate = Gate::new();
        let old = gate.begin().unwrap();
        gate.stop();
        assert_eq!(gate.try_model_changed().unwrap(), 1);
        assert!(!gate.consume_delivery(old, 0));
        assert!(!gate.consume_delivery(old, 1));
        let next = gate.begin().unwrap();
        gate.stop();
        assert!(!gate.consume_delivery(next, 0));
        assert!(gate.consume_delivery(next, 1));
    }

    #[test]
    fn model_change_does_not_pretend_a_live_capture_has_stopped() {
        let mut gate = Gate::new();
        let old = gate.begin().unwrap();
        gate.model_changed();
        assert!(gate.capturing());
        assert!(gate.begin().is_err());
        assert_eq!(gate.stop(), Some(old));
        assert!(!gate.may_deliver(old, 0));
        assert!(!gate.may_deliver(old, 1));
    }

    #[test]
    fn a_failed_begin_leaves_the_active_session_intact() {
        let mut gate = Gate::new();
        let id = gate.begin().unwrap();
        assert!(gate.begin().is_err());
        assert_eq!(gate.current_session(), id);
        assert!(gate.capturing());
        gate.stop();
        assert!(gate.consume_delivery(id, 0));
    }

    #[test]
    fn many_sessions_keep_only_current_session_markers() {
        let mut gate = Gate::new();
        for _ in 0..10_000 {
            let id = gate.begin().unwrap();
            gate.stop();
            assert!(gate.consume_delivery(id, 0));
            gate.cancel();
            assert_eq!(gate.delivered.len(), 1);
            assert_eq!(gate.cancelled.len(), 1);
        }
        let id = gate.begin().unwrap();
        assert!(gate.delivered.is_empty());
        assert!(gate.cancelled.is_empty());
        assert!(!gate.may_deliver(id - 1, 0));
    }

    #[test]
    fn session_exhaustion_returns_an_error_without_reusing_an_id() {
        let mut gate = Gate::new();
        gate.current_session = u64::MAX;
        gate.cancelled.insert(u64::MAX);
        assert!(gate.begin().unwrap_err().contains("counter exhausted"));
        assert_eq!(gate.current_session(), u64::MAX);
        assert!(!gate.capturing());
        assert!(gate.cancelled.contains(&u64::MAX));
        assert!(!gate.may_deliver(0, 0));
    }

    #[test]
    fn model_exhaustion_returns_an_error_without_changing_eligibility() {
        let mut gate = Gate::new();
        let id = gate.begin().unwrap();
        gate.stop();
        gate.model_generation = u64::MAX;
        assert!(
            gate.try_model_changed()
                .unwrap_err()
                .contains("counter exhausted")
        );
        assert_eq!(gate.model_generation(), u64::MAX);
        assert!(gate.may_deliver(id, u64::MAX));
        assert!(!gate.may_deliver(id, 0));
    }
}
