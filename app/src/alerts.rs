//! Low-battery notification rule.
//! - Notify once when a fresh reading is below the device threshold ("Alert below"; same as the amber colour).
//! - Re-arm only after the battery is charging or climbs to threshold + REARM_MARGIN, so a level that
//!   wobbles 20 -> 21 -> 20 does not notify twice.
//! - Sleeping, disconnected or unknown readings never notify (they are not fresh data).
//! - The "already notified" set is persisted in the config, so a restart does not notify again.

pub const REARM_MARGIN: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading { pub percent: Option<u8>, pub charging: bool, pub asleep: bool, pub connected: bool }

/// Returns true when a notification should be shown now. Updates `fired` (the persisted set).
pub fn evaluate(key: &str, r: Reading, threshold: u8, fired: &mut Vec<String>) -> bool {
    let was_fired = fired.iter().any(|k| k == key);
    if !r.connected || r.asleep { return false; }
    let Some(p) = r.percent else { return false };
    if r.charging || threshold == 0 || p >= threshold.saturating_add(REARM_MARGIN) {
        if was_fired { fired.retain(|k| k != key); }
        return false;
    }
    if p < threshold && !was_fired {
        fired.push(key.to_string());
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(p: u8) -> Reading { Reading { percent: Some(p), charging: false, asleep: false, connected: true } }

    #[test]
    fn notifies_once_at_threshold() {
        let mut f = Vec::new();
        assert!(!evaluate("pad", r(25), 20, &mut f));
        assert!(!evaluate("pad", r(20), 20, &mut f), "20% is not below 20%");
        assert!(evaluate("pad", r(19), 20, &mut f));
        assert!(!evaluate("pad", r(18), 20, &mut f));
        assert!(!evaluate("pad", r(12), 20, &mut f));
    }

    #[test]
    fn wobble_does_not_renotify_but_recovery_does() {
        let mut f = Vec::new();
        assert!(evaluate("m", r(18), 20, &mut f));
        assert!(!evaluate("m", r(21), 20, &mut f));
        assert!(!evaluate("m", r(20), 20, &mut f));
        assert!(!evaluate("m", r(26), 20, &mut f)); // re-armed
        assert!(evaluate("m", r(19), 20, &mut f));
    }

    #[test]
    fn charging_rearms_and_suppresses() {
        let mut f = Vec::new();
        assert!(evaluate("h", r(10), 20, &mut f));
        let charging = Reading { charging: true, ..r(11) };
        assert!(!evaluate("h", charging, 20, &mut f));
        assert!(f.is_empty());
        assert!(evaluate("h", r(11), 20, &mut f), "unplugged while still low: notify again");
    }

    #[test]
    fn stale_readings_are_ignored() {
        let mut f = Vec::new();
        assert!(!evaluate("k", Reading { asleep: true, ..r(5) }, 20, &mut f));
        assert!(!evaluate("k", Reading { connected: false, ..r(5) }, 20, &mut f));
        assert!(!evaluate("k", Reading { percent: None, ..r(5) }, 20, &mut f));
        assert!(!evaluate("k", r(5), 0, &mut f), "threshold 0 disables");
        assert!(f.is_empty());
    }

    #[test]
    fn persisted_state_survives_restart() {
        let mut f = vec!["pad".to_string()];
        assert!(!evaluate("pad", r(12), 20, &mut f));
    }
}
