use std::collections::HashMap;
use std::mem;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;

use crate::{
    config::UpdateMode,
    database::{Database, ImportMode},
    tinfo, twarn,
};

/// Which input class an event belongs to — drives the peak-rate accounting.
/// `Keyboard` feeds KPS (keys per second), `MouseClick` feeds CPS (clicks
/// per second). `Other` (e.g. scroll-direction markers) is counted for the
/// per-key totals but does NOT contribute to either rate peak.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Keyboard,
    MouseClick,
    Other,
}

/// Result of `prepare_save`.  `delta` is always populated for the
/// current day; on a day-rollover `is_rollover` is set and the caller
/// must persist yesterday's snapshot (accessible via `yesterday_snapshot`)
/// before letting the in-memory state move on.  In `Diff` mode (the
/// common case) callers only need `delta` and can ignore
/// `yesterday_snapshot`.
pub struct SaveResult {
    pub date: String,
    pub delta: HashMap<String, u64>,
    /// Snapshot of the *previous* day on rollover, otherwise empty.
    pub yesterday_snapshot: HashMap<String, u64>,
    pub is_rollover: bool,
    /// Peak keys-per-second observed so far *today* (non-rollover path).
    pub peak_kps: u64,
    /// Peak clicks-per-second observed so far *today* (non-rollover path).
    pub peak_cps: u64,
    /// Yesterday's peak KPS, populated only on rollover.
    pub yesterday_peak_kps: u64,
    /// Yesterday's peak CPS, populated only on rollover.
    pub yesterday_peak_cps: u64,
    /// Per-app snapshot of *yesterday* on rollover, otherwise empty.
    pub app_yesterday: HashMap<String, (u64, u64)>,
}

pub struct MonitorData {
    pub base_counts: HashMap<String, u64>,
    pub incremental_counts: HashMap<String, u64>,
    pub today: String,
    /// Peak keys-per-second for the current day (in-memory, flushed on save).
    peak_kps: u64,
    /// Peak clicks-per-second for the current day.
    peak_cps: u64,
    /// Per-second running counters for the current wall-clock second.
    cur_sec_keys: u64,
    cur_sec_clicks: u64,
    /// Wall-clock second the `cur_sec_*` counters belong to.
    cur_sec_epoch: u64,
    /// Per-app cumulative (keys, clicks) already flushed to DB.
    app_base: HashMap<String, (u64, u64)>,
    /// Per-app incremental (keys, clicks) since last save.
    app_incr: HashMap<String, (u64, u64)>,
}

/// Truncated unix seconds; used to bucket events into 1-second windows for
/// the KPS/CPS peak calculation.
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl MonitorData {
    pub fn new(db: &Database) -> Self {
        let today_str = Local::now().format("%Y-%m-%d").to_string();
        let base = db.get_stats_for_day(&today_str);
        // Resume today's peak from a previous session if it was already saved.
        let (peak_kps, peak_cps) = db
            .get_daily_summary(&today_str)
            .unwrap_or((0, 0));

        tinfo!("data", "Data loading...");
        if base.is_empty() {
            tinfo!("data",
                "No data found for {} in database, starting from scratch.",
                today_str
            );
        } else {
            tinfo!("data",
                "Successfully loaded base data for {} from database.",
                today_str
            );
        }

        let start_epoch = now_secs();
        Self {
            base_counts: base,
            incremental_counts: HashMap::new(),
            today: today_str,
            peak_kps,
            peak_cps,
            cur_sec_keys: 0,
            cur_sec_clicks: 0,
            cur_sec_epoch: start_epoch,
            app_base: HashMap::new(),
            app_incr: HashMap::new(),
        }
    }

    /// Record an input event of the given kind. Always increments the
    /// per-key count; `Keyboard`/`MouseClick` events additionally update the
    /// rolling 1-second window that produces the daily peak KPS / CPS.
    pub fn record_event(&mut self, key_name: &str, kind: EventKind, app: &str) {
        *self
            .incremental_counts
            .entry(key_name.to_string())
            .or_insert(0) += 1;

        if kind == EventKind::Other {
            return;
        }

        let sec = now_secs();
        if sec != self.cur_sec_epoch {
            // Second boundary crossed: settle the window, then start fresh.
            self.peak_kps = self.peak_kps.max(self.cur_sec_keys);
            self.peak_cps = self.peak_cps.max(self.cur_sec_clicks);
            self.cur_sec_keys = 0;
            self.cur_sec_clicks = 0;
            self.cur_sec_epoch = sec;
        }
        match kind {
            EventKind::Keyboard => {
                self.cur_sec_keys += 1;
                self.app_incr.entry(app.to_string()).or_insert((0, 0)).0 += 1;
            }
            EventKind::MouseClick => {
                self.cur_sec_clicks += 1;
                self.app_incr.entry(app.to_string()).or_insert((0, 0)).1 += 1;
            }
            EventKind::Other => {}
        }
    }

    /// Convenience for non-key/non-click counters (e.g. scroll direction).
    #[allow(dead_code)]
    pub fn increase_count(&mut self, key_name: &str) {
        self.record_event(key_name, EventKind::Other, "unknown");
    }

    pub fn get_key_counts(&self) -> HashMap<String, u64> {
        let mut total = self.base_counts.clone();
        for (key, value) in &self.incremental_counts {
            *total.entry(key.clone()).or_insert(0) += value;
        }
        total
    }

    pub fn import_today_data(&mut self, data: &HashMap<String, u64>, mode: ImportMode) {
        match mode {
            ImportMode::Overwrite => {
                self.base_counts = data.clone();
            }
            ImportMode::Merge => {
                for (k, v) in data {
                    *self.base_counts.entry(k.clone()).or_insert(0) += v;
                }
            }
        }
    }

    /// Merges incremental into base and returns a SaveResult.  In the
    /// common `Diff` save path only `delta` is populated — the full
    /// snapshot is no longer cloned on every tick.  On rollover, the
    /// yesterday snapshot is taken once and stashed in the result.
    pub fn prepare_save(&mut self) -> Option<SaveResult> {
        let today_str = Local::now().format("%Y-%m-%d").to_string();

        if self.today != today_str {
            // Day rollover: base_counts belong to yesterday, so capture
            // them and reset. Settle the current second window first so the
            // final partial second is not lost from the peak.
            self.peak_kps = self.peak_kps.max(self.cur_sec_keys);
            self.peak_cps = self.peak_cps.max(self.cur_sec_clicks);
            let yesterday_peak_kps = self.peak_kps;
            let yesterday_peak_cps = self.peak_cps;
            let yesterday_snapshot = mem::take(&mut self.base_counts);
            let app_yesterday = mem::take(&mut self.app_base);
            let old_today = mem::replace(&mut self.today, today_str);
            // Merge any pending per-app increments into today's cumulative base.
            for (app, (keys, clicks)) in self.app_incr.drain() {
                let entry = self.app_base.entry(app).or_insert((0, 0));
                entry.0 += keys;
                entry.1 += clicks;
            }
            for (key, value) in self.incremental_counts.drain() {
                *self.base_counts.entry(key).or_insert(0) += value;
            }
            // Reset peak accounting for the new day.
            self.peak_kps = 0;
            self.peak_cps = 0;
            self.cur_sec_keys = 0;
            self.cur_sec_clicks = 0;
            self.cur_sec_epoch = now_secs();
            return Some(SaveResult {
                date: old_today,
                delta: HashMap::new(),
                yesterday_snapshot,
                is_rollover: true,
                peak_kps: 0,
                peak_cps: 0,
                yesterday_peak_kps,
                yesterday_peak_cps,
                app_yesterday,
            });
        }

        if self.incremental_counts.is_empty() {
            return None;
        }

        // Settle any open second window before reporting today's peak.
        self.peak_kps = self.peak_kps.max(self.cur_sec_keys);
        self.peak_cps = self.peak_cps.max(self.cur_sec_clicks);

        let delta = mem::take(&mut self.incremental_counts);
        for (key, value) in &delta {
            *self.base_counts.entry(key.clone()).or_insert(0) += value;
        }
        // Merge pending per-app increments into today's cumulative base.
        for (app, (keys, clicks)) in self.app_incr.drain() {
            let entry = self.app_base.entry(app).or_insert((0, 0));
            entry.0 += keys;
            entry.1 += clicks;
        }
        Some(SaveResult {
            date: self.today.clone(),
            delta,
            yesterday_snapshot: HashMap::new(),
            is_rollover: false,
            peak_kps: self.peak_kps,
            peak_cps: self.peak_cps,
            yesterday_peak_kps: 0,
            yesterday_peak_cps: 0,
            app_yesterday: HashMap::new(),
        })
    }

    pub fn save_to_db(&mut self, db: &mut Database, update_mode: &UpdateMode) {
        if let Some(result) = self.prepare_save() {
            if result.is_rollover {
                if let Err(e) = db.upsert_day_stats(&result.date, &result.yesterday_snapshot) {
                    twarn!("data", "Rollover save failed for {}: {}", result.date, e);
                }
                // Persist yesterday's peak KPS/CPS to its own summary row.
                let _ = db.upsert_daily_summary(
                    &result.date,
                    result.yesterday_peak_kps,
                    result.yesterday_peak_cps,
                );
                let _ = db.upsert_daily_app_stats(&result.date, &result.app_yesterday);
                if !self.base_counts.is_empty() {
                    let _ = db.upsert_day_stats(&self.today, &self.base_counts);
                }
                if !self.app_base.is_empty() {
                    let _ = db.upsert_daily_app_stats(&self.today, &self.app_base);
                }
            } else {
                match update_mode {
                    UpdateMode::Diff => {
                        if let Err(e) = db.merge_incremental_stats(&result.date, &result.delta) {
                            twarn!("data", "Save (diff) failed for {}: {}", result.date, e);
                        }
                    }
                    UpdateMode::Full => {
                        if let Err(e) = db.upsert_day_stats(&result.date, &self.get_key_counts()) {
                            twarn!("data", "Save (full) failed for {}: {}", result.date, e);
                        }
                    }
                }
                // Keep the running daily peak updated.
                if let Err(e) = db.upsert_daily_summary(&result.date, result.peak_kps, result.peak_cps) {
                    twarn!("data", "Save summary failed for {}: {}", result.date, e);
                }
                // Flush per-app cumulative (keys, clicks).
                if let Err(e) = db.upsert_daily_app_stats(&result.date, &self.app_base) {
                    twarn!("data", "Save app stats failed for {}: {}", result.date, e);
                }
            }
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_empty() -> MonitorData {
        let today = Local::now().format("%Y-%m-%d").to_string();
        MonitorData {
            base_counts: HashMap::new(),
            incremental_counts: HashMap::new(),
            today,
            peak_kps: 0,
            peak_cps: 0,
            cur_sec_keys: 0,
            cur_sec_clicks: 0,
            cur_sec_epoch: now_secs(),
            app_base: HashMap::new(),
            app_incr: HashMap::new(),
        }
    }

    fn make_today() -> String {
        Local::now().format("%Y-%m-%d").to_string()
    }

    fn make_db() -> Database {
        Database::new(":memory:")
    }

    #[test]
    fn test_increase_count_new_key() {
        let mut data = make_empty();
        data.increase_count("a");
        assert_eq!(data.incremental_counts.get("a"), Some(&1));
    }

    #[test]
    fn test_increase_count_existing_key() {
        let mut data = make_empty();
        data.increase_count("a");
        data.increase_count("a");
        data.increase_count("a");
        assert_eq!(data.incremental_counts.get("a"), Some(&3));
    }

    #[test]
    fn test_increase_count_multiple_keys() {
        let mut data = make_empty();
        data.increase_count("a");
        data.increase_count("b");
        data.increase_count("a");
        assert_eq!(data.incremental_counts.get("a"), Some(&2));
        assert_eq!(data.incremental_counts.get("b"), Some(&1));
    }

    #[test]
    fn test_get_key_counts_empty() {
        let data = make_empty();
        let counts = data.get_key_counts();
        assert!(counts.is_empty());
    }

    #[test]
    fn test_get_key_counts_incremental_only() {
        let mut data = make_empty();
        data.increase_count("x");
        data.increase_count("x");
        let counts = data.get_key_counts();
        assert_eq!(counts.get("x"), Some(&2));
        assert_eq!(counts.len(), 1);
    }

    #[test]
    fn test_get_key_counts_merges_base_and_incremental() {
        let mut data = make_empty();
        data.base_counts.insert("existing".to_string(), 10);
        data.increase_count("new");
        data.increase_count("existing");

        let counts = data.get_key_counts();
        assert_eq!(counts.get("existing"), Some(&11));
        assert_eq!(counts.get("new"), Some(&1));
    }

    #[test]
    fn test_get_key_counts_does_not_mutate_base() {
        let mut data = make_empty();
        data.base_counts.insert("k".to_string(), 5);
        data.increase_count("k");
        let _ = data.get_key_counts();
        assert_eq!(data.base_counts.get("k"), Some(&5));
    }

    #[test]
    fn test_save_to_db_merges_and_clears_incremental() {
        let mut db = make_db();
        let today = make_today();

        // Pre-populate DB with base data
        let mut base = HashMap::new();
        base.insert("a".to_string(), 10);
        let _ = db.upsert_day_stats(&today, &base);

        // Load from DB and add incremental
        let mut data = MonitorData {
            base_counts: db.get_stats_for_day(&today),
            incremental_counts: HashMap::new(),
            today: today.clone(),
            peak_kps: 0,
            peak_cps: 0,
            cur_sec_keys: 0,
            cur_sec_clicks: 0,
            cur_sec_epoch: now_secs(),
            app_base: HashMap::new(),
            app_incr: HashMap::new(),
        };
        data.increase_count("a");
        data.increase_count("b");

        data.save_to_db(&mut db, &UpdateMode::Diff);

        assert!(data.incremental_counts.is_empty());
        assert_eq!(data.base_counts.get("a"), Some(&11));
        assert_eq!(data.base_counts.get("b"), Some(&1));

        // DB should reflect merged values (base from earlier + delta now)
        let saved = db.get_stats_for_day(&today);
        assert_eq!(saved.get("a"), Some(&11));
        assert_eq!(saved.get("b"), Some(&1));
    }

    #[test]
    fn test_save_to_db_empty_incremental_does_nothing() {
        let mut db = make_db();
        let mut data = make_empty();
        data.base_counts.insert("k".to_string(), 7);

        data.save_to_db(&mut db, &UpdateMode::Full);

        assert_eq!(data.base_counts.get("k"), Some(&7));
        let saved = db.get_stats_for_day("2026-06-22");
        assert!(saved.is_empty());
    }

    #[test]
    fn test_save_to_db_day_rollover_clears_base() {
        let mut db = make_db();
        let mut data = make_empty();
        let today = make_today();
        // Use real (mappable) static labels. Under the wide-table storage model
        // only slots.rs-mappable labels are persisted; the old long-table version
        // of this test used synthetic "old"/"new_day" strings that are no longer
        // representable and were silently dropped by the backend.
        data.base_counts.insert("a".to_string(), 99);
        data.today = "2000-01-01".to_string();
        data.increase_count("b");

        // save_to_db handles both saves: flushes yesterday, persists today
        data.save_to_db(&mut db, &UpdateMode::Full);

        assert_eq!(data.today, today);
        assert!(data.incremental_counts.is_empty());
        assert_eq!(data.base_counts.get("b"), Some(&1), "new day's data in base");
        assert!(!data.base_counts.contains_key("a"), "yesterday's data cleared on rollover");

        let saved = db.get_stats_for_day(&today);
        assert_eq!(saved.get("b"), Some(&1), "new data in today's db entry");
        let old_saved = db.get_stats_for_day("2000-01-01");
        assert_eq!(old_saved.get("a"), Some(&99), "old base saved to yesterday's date");
    }

    #[test]
    fn test_wide_table_only_persists_mappable_labels() {
        // Under the wide-table model only slots.rs-mappable labels are stored.
        // Static labels and `unknown_{vk}` (option C) persist; arbitrary strings
        // are dropped because they cannot map to a fixed column. This documents
        // why the rollover test above must use real labels.
        let mut db = make_db();
        let today = make_today();
        let mut stats = HashMap::new();
        stats.insert("a".to_string(), 5);
        stats.insert("unknown_65".to_string(), 7);
        stats.insert("totally_made_up".to_string(), 99);
        let _ = db.upsert_day_stats(&today, &stats);

        let saved = db.get_stats_for_day(&today);
        assert_eq!(saved.get("a"), Some(&5));
        assert_eq!(saved.get("unknown_65"), Some(&7));
        assert_eq!(saved.get("totally_made_up"), None, "unmappable label must be dropped");
        assert_eq!(saved.len(), 2);
    }

    #[test]
    fn test_prepare_save_returns_delta() {
        let mut data = make_empty();
        let today = make_today();
        data.today = today.clone();
        data.increase_count("a");
        data.increase_count("b");

        let result = data.prepare_save();
        assert!(result.is_some());
        let result = result.unwrap();
        assert_eq!(result.date, today);
        assert!(!result.is_rollover);
        assert_eq!(result.delta.get("a"), Some(&1));
        assert_eq!(result.delta.get("b"), Some(&1));
        let snapshot = data.get_key_counts();
        assert_eq!(snapshot.get("a"), Some(&1));
        assert_eq!(snapshot.get("b"), Some(&1));
    }

    #[test]
    fn test_prepare_save_rollover_has_empty_delta() {
        let mut data = make_empty();
        data.today = "2000-01-01".to_string();
        data.base_counts.insert("old".to_string(), 42);

        let result = data.prepare_save();
        assert!(result.is_some());
        let result = result.unwrap();
        assert_eq!(result.date, "2000-01-01");
        assert!(result.is_rollover);
        assert!(result.delta.is_empty());
        assert_eq!(result.yesterday_snapshot.get("old"), Some(&42));
    }

    #[test]
    fn test_save_to_db_merges_incrementally() {
        let mut db = make_db();
        let today = make_today();

        // Pre-populate DB with base data (simulates previous session)
        let mut base = HashMap::new();
        base.insert("a".to_string(), 10);
        let _ = db.upsert_day_stats(&today, &base);

        // Load from DB (simulates MonitorData::new)
        let mut data = MonitorData {
            base_counts: db.get_stats_for_day(&today),
            incremental_counts: HashMap::new(),
            today: today.clone(),
            peak_kps: 0,
            peak_cps: 0,
            cur_sec_keys: 0,
            cur_sec_clicks: 0,
            cur_sec_epoch: now_secs(),
            app_base: HashMap::new(),
            app_incr: HashMap::new(),
        };
        assert_eq!(data.base_counts.get("a"), Some(&10));

        // New keypresses since last save
        data.increase_count("a");
        data.increase_count("b");
        data.save_to_db(&mut db, &UpdateMode::Diff);

        // Verify: incremental merge should have added to existing
        let saved = db.get_stats_for_day(&today);
        assert_eq!(saved.get("a"), Some(&11), "a was 10, incremented by 1 -> 11");
        assert_eq!(saved.get("b"), Some(&1), "b new -> 1");

        // Another round of diffs
        data.increase_count("a");
        data.increase_count("c");
        data.save_to_db(&mut db, &UpdateMode::Diff);

        let saved = db.get_stats_for_day(&today);
        assert_eq!(saved.get("a"), Some(&12), "a was 11, incremented by 1 -> 12");
        assert_eq!(saved.get("b"), Some(&1), "b unchanged");
        assert_eq!(saved.get("c"), Some(&1), "c new -> 1");
    }

    #[test]
    fn test_record_event_attributes_by_app() {
        let mut data = make_empty();
        let today = make_today();

        // Keys in app A, clicks in app B, a scroll (Other) in app A.
        data.record_event("a", EventKind::Keyboard, "code.exe");
        data.record_event("a", EventKind::Keyboard, "code.exe");
        data.record_event("left", EventKind::MouseClick, "explorer.exe");
        data.record_event("m_scroll_up", EventKind::Other, "code.exe");

        let mut db = make_db();
        data.save_to_db(&mut db, &UpdateMode::Full);

        let app_stats = db.get_daily_app_stats_range(&today, &today);
        assert_eq!(app_stats.get("code.exe"), Some(&(2u64, 0u64)), "code.exe: 2 keys, 0 clicks");
        assert_eq!(app_stats.get("explorer.exe"), Some(&(0u64, 1u64)), "explorer.exe: 0 keys, 1 click");
        // Scroll (Other) does NOT contribute to keys/clicks per app.
        assert_eq!(app_stats.get("code.exe").map(|(_, c)| c), Some(&0u64));
    }
}
