use crate::db::{self, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// Whether the profile's interval moved from 15 minutes, the former default,
/// to the current one: a field of the configuration, written with the move,
/// so the move happens once.
pub(crate) const MIGRATED: &str = "syncMinutesMigrated";

pub(crate) struct Interval(Duration);

impl Interval {
    const JITTER_DIVISOR: u32 = 5;
    const FIRST_RETRY: Duration = Duration::from_secs(30);
    /// The interval of a profile that hasn't saved one, in minutes.
    const DEFAULT_MINUTES: u64 = 5;

    pub(crate) fn from_config(config: &Value) -> Self {
        let minutes = config["syncMinutes"]
            .as_u64()
            .unwrap_or(Self::DEFAULT_MINUTES);
        Self(Duration::from_secs(minutes.clamp(1, 1440) * 60))
    }

    pub(crate) fn duration(&self) -> Duration {
        self.0
    }

    pub(crate) fn stale_after(&self) -> Duration {
        (2 * self.0 + self.0 / Self::JITTER_DIVISOR).max(Duration::from_secs(300))
    }

    pub(crate) fn retry(&self, attempts: u32) -> Duration {
        let doublings = attempts.saturating_sub(1).min(16);
        (Self::FIRST_RETRY * 2u32.pow(doublings)).min(self.0)
    }
}

/// Moves a profile still on 15 minutes, the former default, to the current
/// default, once. An interval someone picked in Settings stays. Only the app
/// runs it, as it starts and before it takes a Settings save, so the two
/// can't race: nothing else writes the configuration.
pub(crate) fn adopt_default(db: &rusqlite::Connection) -> Result<()> {
    let mut config = db::get(db, "config")?;
    // A profile without a configuration has nothing to move.
    if !config.is_object() || !config[MIGRATED].is_null() {
        return Ok(());
    }
    let moved = config["syncMinutes"] == 15 && config["syncMinutesChosen"] != true;
    if moved {
        config["syncMinutes"] = json!(Interval::DEFAULT_MINUTES);
    }
    config[MIGRATED] = json!(moved);
    db::set(db, "config", &config)
}

pub(crate) fn jitter(device: &str, project: &str, base: Duration) -> Duration {
    let digest = Sha256::digest(format!("{device}:{project}"));
    let hash = u32::from_be_bytes(digest[..4].try_into().unwrap());
    let bound = (base / Interval::JITTER_DIVISOR).as_millis() as u64;
    Duration::from_millis(u64::from(hash) * bound / u64::from(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_offsets_are_stable_and_spread_inside_timer_and_retry_bounds() {
        for base in [Duration::from_secs(900), Duration::from_secs(30)] {
            let offsets = |device: &str| {
                (0..12)
                    .map(|project| jitter(device, &project.to_string(), base))
                    .collect::<Vec<_>>()
            };
            let first = offsets("mac-a");
            assert!(first.iter().all(|offset| *offset <= base / 5));
            assert_eq!(first, offsets("mac-a"));
            assert_ne!(first, offsets("mac-b"));
            assert!(first.windows(2).any(|pair| pair[0] != pair[1]));
        }
    }

    #[test]
    fn a_profile_without_an_interval_syncs_every_five_minutes() {
        let interval = Interval::from_config(&serde_json::json!({}));
        assert_eq!(interval.duration(), Duration::from_secs(5 * 60));
    }

    #[test]
    fn retries_double_from_thirty_seconds_up_to_the_interval() {
        let interval = Interval(Duration::from_secs(300));
        let waits: Vec<_> = (1..=6).map(|n| interval.retry(n).as_secs()).collect();
        assert_eq!(waits, [30, 60, 120, 240, 300, 300]);
        assert_eq!(interval.retry(u32::MAX), Duration::from_secs(300));
    }
}
