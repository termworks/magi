//! Pure turn-loop stall and spin detection across consecutive tool rounds.

use std::collections::{HashMap, VecDeque};

const MAX_EDIT_HISTORY: usize = 64;
const ERROR_NUDGE_ROUNDS: u32 = 4;
const ERROR_STOP_ROUNDS: u32 = 6;
const OSCILLATION_STOP_COUNT: u32 = 2;

/// Summary of one executed tool call for stall tracking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutcome<'a> {
    pub is_error: bool,
    pub edit: Option<EditTransition<'a>>,
}

/// Content transition produced by a successful edit or write on a file path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditTransition<'a> {
    pub path: &'a str,
    pub old_hash: u64,
    pub new_hash: u64,
}

/// Intervention recommended after evaluating a completed tool round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StallSignal {
    None,
    Nudge {
        reason: &'static str,
        rounds: u32,
        guidance: String,
    },
    Stop {
        reason: &'static str,
        rounds: u32,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EditRecord {
    old_hash: u64,
    new_hash: u64,
}

/// Rolling detector for consecutive failing rounds and oscillating edits.
#[derive(Debug, Default, Clone)]
pub struct StallDetector {
    error_rounds: u32,
    nudged_errors: bool,
    edit_order: VecDeque<String>,
    edit_history: HashMap<String, Vec<EditRecord>>,
    oscillations: HashMap<String, u32>,
}

impl StallDetector {
    /// Create an empty detector for one prompt run.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Observe all completed tool calls from one round and return any stall intervention.
    pub fn observe_round(&mut self, outcomes: &[ToolOutcome<'_>]) -> StallSignal {
        if outcomes.is_empty() {
            return StallSignal::None;
        }

        if let Some(signal) = self.check_edits(outcomes) {
            return signal;
        }

        let all_failed = outcomes.iter().all(|o| o.is_error);
        if all_failed {
            self.error_rounds = self.error_rounds.saturating_add(1);
            if self.error_rounds >= ERROR_STOP_ROUNDS {
                return StallSignal::Stop {
                    reason: "consecutive_errors",
                    rounds: self.error_rounds,
                    message: format!(
                        "Stall guard: stopped after {} consecutive rounds where every tool call failed. Try steering with more context or switching models via :model.",
                        self.error_rounds
                    ),
                };
            }
            if self.error_rounds >= ERROR_NUDGE_ROUNDS && !self.nudged_errors {
                self.nudged_errors = true;
                return StallSignal::Nudge {
                    reason: "consecutive_errors",
                    rounds: self.error_rounds,
                    guidance: format!(
                        "Stall guard: {} consecutive tool rounds failed without progress. Step back, re-read the exact error and relevant files, and try a different approach rather than repeating variations.",
                        self.error_rounds
                    ),
                };
            }
        } else {
            self.error_rounds = 0;
            self.nudged_errors = false;
        }

        StallSignal::None
    }

    fn check_edits(&mut self, outcomes: &[ToolOutcome<'_>]) -> Option<StallSignal> {
        let mut signal = None;
        for outcome in outcomes {
            if outcome.is_error {
                continue;
            }
            let Some(edit) = &outcome.edit else {
                continue;
            };
            if edit.old_hash == edit.new_hash {
                continue;
            }
            let reverted =
                self.edit_history.get(edit.path).is_some_and(|history| {
                    history.iter().rev().take(6).any(|prev| {
                        prev.old_hash == edit.new_hash && prev.new_hash == edit.old_hash
                    })
                });

            if !self.edit_history.contains_key(edit.path) {
                if self.edit_order.len() >= MAX_EDIT_HISTORY
                    && let Some(evicted) = self.edit_order.pop_front()
                {
                    self.edit_history.remove(&evicted);
                    self.oscillations.remove(&evicted);
                }
                self.edit_order.push_back(edit.path.to_owned());
            }
            let history = self.edit_history.entry(edit.path.to_owned()).or_default();
            if history.len() >= 16 {
                history.remove(0);
            }
            history.push(EditRecord {
                old_hash: edit.old_hash,
                new_hash: edit.new_hash,
            });

            if reverted {
                let count = self.oscillations.entry(edit.path.to_owned()).or_insert(0);
                *count = count.saturating_add(1);
                if *count >= OSCILLATION_STOP_COUNT {
                    return Some(StallSignal::Stop {
                        reason: "oscillating_edit",
                        rounds: *count,
                        message: format!(
                            "Stall guard: stopped after repeated oscillating edits on `{}`. Review the diff, provide guidance, or switch models with :model.",
                            edit.path
                        ),
                    });
                }
                signal = Some(StallSignal::Nudge {
                    reason: "oscillating_edit",
                    rounds: *count,
                    guidance: format!(
                        "Stall guard: `{}` was edited back to a previous version (oscillating edit). Stop toggling the same code and diagnose the root cause before editing again.",
                        edit.path
                    ),
                });
            }
        }
        signal
    }
}

/// Deterministic FNV-1a 64-bit hash for comparing edit snippets without extra dependencies.
#[must_use]
pub fn hash_snippet(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nudges_then_stops_on_consecutive_failing_rounds() {
        let mut detector = StallDetector::new();
        let failed = [ToolOutcome {
            is_error: true,
            edit: None,
        }];
        assert_eq!(detector.observe_round(&failed), StallSignal::None);
        assert_eq!(detector.observe_round(&failed), StallSignal::None);
        assert_eq!(detector.observe_round(&failed), StallSignal::None);
        assert!(matches!(
            detector.observe_round(&failed),
            StallSignal::Nudge {
                reason: "consecutive_errors",
                rounds: 4,
                ..
            }
        ));
        assert_eq!(detector.observe_round(&failed), StallSignal::None);
        assert!(matches!(
            detector.observe_round(&failed),
            StallSignal::Stop {
                reason: "consecutive_errors",
                rounds: 6,
                ..
            }
        ));
    }

    #[test]
    fn success_resets_error_streak() {
        let mut detector = StallDetector::new();
        let failed = [ToolOutcome {
            is_error: true,
            edit: None,
        }];
        let ok = [ToolOutcome {
            is_error: false,
            edit: None,
        }];
        for _ in 0..3 {
            assert_eq!(detector.observe_round(&failed), StallSignal::None);
        }
        assert_eq!(detector.observe_round(&ok), StallSignal::None);
        for _ in 0..3 {
            assert_eq!(detector.observe_round(&failed), StallSignal::None);
        }
        assert!(matches!(
            detector.observe_round(&failed),
            StallSignal::Nudge { .. }
        ));
    }

    #[test]
    fn detects_oscillating_edits_on_same_path() {
        let mut detector = StallDetector::new();
        let a = hash_snippet("fn x() { 1 }");
        let b = hash_snippet("fn x() { 2 }");
        let a_to_b = [ToolOutcome {
            is_error: false,
            edit: Some(EditTransition {
                path: "src/lib.rs",
                old_hash: a,
                new_hash: b,
            }),
        }];
        let b_to_a = [ToolOutcome {
            is_error: false,
            edit: Some(EditTransition {
                path: "src/lib.rs",
                old_hash: b,
                new_hash: a,
            }),
        }];
        assert_eq!(detector.observe_round(&a_to_b), StallSignal::None);
        assert!(matches!(
            detector.observe_round(&b_to_a),
            StallSignal::Nudge {
                reason: "oscillating_edit",
                rounds: 1,
                ..
            }
        ));
        assert!(matches!(
            detector.observe_round(&a_to_b),
            StallSignal::Stop {
                reason: "oscillating_edit",
                rounds: 2,
                ..
            }
        ));
    }
}
