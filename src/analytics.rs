//! Local minute-level activity journal. Never stores typed text or window titles.
use crate::data::EventKind;
use chrono::{Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Bucket {
    pub minute: i64,
    pub date: String,
    pub app: String,
    pub keys: u64,
    pub clicks: u64,
    pub scrolls: u64,
    pub active_mask: u64,
}
impl Bucket {
    fn merge(&mut self, other: &Self) {
        self.keys += other.keys;
        self.clicks += other.clicks;
        self.scrolls += other.scrolls;
        self.active_mask |= other.active_mask;
    }
}
#[derive(Default)]
pub struct ActivityBuffer {
    pub pending: BTreeMap<(i64, Arc<str>), Bucket>,
}
impl ActivityBuffer {
    /// Record an event into the minute bucket. `epoch_secs` is the event's
    /// whole unix second (computed once on the hot path); the local date is
    /// derived lazily only when a new `(minute, app)` bucket is created.
    pub fn record_at(&mut self, epoch_secs: i64, kind: EventKind, app: &Arc<str>) {
        let minute = epoch_secs.div_euclid(60) * 60;
        let second = epoch_secs.rem_euclid(60) as u32;
        let row = self
            .pending
            .entry((minute, Arc::clone(app)))
            .or_insert_with(|| Bucket {
                minute,
                date: Local
                    .timestamp_opt(epoch_secs, 0)
                    .single()
                    .map(|t| t.format("%Y-%m-%d").to_string())
                    .unwrap_or_default(),
                app: app.to_string(),
                ..Bucket::default()
            });
        match kind {
            EventKind::Keyboard => row.keys += 1,
            EventKind::MouseClick => row.clicks += 1,
            EventKind::Other => row.scrolls += 1,
        }
        row.active_mask |= 1_u64 << second;
    }
}
pub struct ActivityStore {
    conn: Connection,
}
impl ActivityStore {
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        crate::storage::verify_writable(&conn, &path.display().to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS minute_activity (
                minute INTEGER NOT NULL, date TEXT NOT NULL, app TEXT NOT NULL,
                keys INTEGER NOT NULL, clicks INTEGER NOT NULL, scrolls INTEGER NOT NULL,
                active_mask INTEGER NOT NULL, PRIMARY KEY(minute, app));
            CREATE INDEX IF NOT EXISTS activity_date ON minute_activity(date);",
        )
        .map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }
    /// Commit the entire pending delta atomically. Caller only clears it on success.
    pub fn flush(&mut self, rows: &BTreeMap<(i64, Arc<str>), Bucket>) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        for b in rows.values() {
            tx.execute(
                "INSERT INTO minute_activity VALUES(?1,?2,?3,?4,?5,?6,?7)
                ON CONFLICT(minute,app) DO UPDATE SET keys=keys+excluded.keys,
                clicks=clicks+excluded.clicks,scrolls=scrolls+excluded.scrolls,
                active_mask=active_mask | excluded.active_mask",
                params![
                    b.minute,
                    b.date,
                    b.app,
                    i64::try_from(b.keys).map_err(|_| "按键计数过大")?,
                    i64::try_from(b.clicks).map_err(|_| "点击计数过大")?,
                    i64::try_from(b.scrolls).map_err(|_| "滚动计数过大")?,
                    i64::try_from(b.active_mask).map_err(|_| "活动秒位图无效")?
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }
    pub fn range(&self, start: &str, end: &str) -> Result<Vec<Bucket>, String> {
        let mut query = self.conn.prepare("SELECT minute,date,app,keys,clicks,scrolls,active_mask FROM minute_activity WHERE date BETWEEN ?1 AND ?2 ORDER BY minute,app").map_err(|e| e.to_string())?;
        let rows = query
            .query_map(params![start, end], |r| {
                Ok(Bucket {
                    minute: r.get(0)?,
                    date: r.get(1)?,
                    app: r.get(2)?,
                    keys: u64::try_from(r.get::<_, i64>(3)?)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    clicks: u64::try_from(r.get::<_, i64>(4)?)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    scrolls: u64::try_from(r.get::<_, i64>(5)?)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    active_mask: u64::try_from(r.get::<_, i64>(6)?)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    /// Database plus in-memory deltas, for backup even when saving is blocked.
    pub fn snapshot(
        &self,
        pending: &BTreeMap<(i64, Arc<str>), Bucket>,
    ) -> Result<Vec<Bucket>, String> {
        let mut rows: BTreeMap<(i64, String), Bucket> = self
            .range("0001-01-01", "9999-12-31")?
            .into_iter()
            .map(|b| ((b.minute, b.app.clone()), b))
            .collect();
        for bucket in pending.values() {
            rows.entry((bucket.minute, bucket.app.clone()))
                .and_modify(|b| b.merge(bucket))
                .or_insert_with(|| bucket.clone());
        }
        Ok(rows.into_values().collect())
    }
    #[cfg(test)]
    pub(crate) fn block_writes_for_test(&self) {
        self.conn.execute_batch("PRAGMA query_only=ON").unwrap();
    }
    /// Upsert imported rows, not add: restoring the same backup twice is safe.
    pub fn replace_import(&mut self, rows: &[Bucket]) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        for b in rows {
            tx.execute("INSERT INTO minute_activity VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(minute,app) DO UPDATE SET date=excluded.date,keys=excluded.keys,clicks=excluded.clicks,scrolls=excluded.scrolls,active_mask=excluded.active_mask",params![b.minute,b.date,b.app,i64::try_from(b.keys).map_err(|_|"按键计数过大")?,i64::try_from(b.clicks).map_err(|_|"点击计数过大")?,i64::try_from(b.scrolls).map_err(|_|"滚动计数过大")?,i64::try_from(b.active_mask).map_err(|_|"活动秒位图无效")?]).map_err(|e|e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }
    pub fn coverage_start(&self) -> Option<String> {
        self.conn
            .query_row("SELECT MIN(date) FROM minute_activity", [], |r| r.get(0))
            .ok()
            .flatten()
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ActivityPoint {
    pub label: String,
    pub keys: u64,
    pub clicks: u64,
    pub scrolls: u64,
    pub active_seconds: u64,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct AppActivity {
    pub app: String,
    pub keys: u64,
    pub clicks: u64,
    pub scrolls: u64,
    pub active_seconds: u64,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct Session {
    pub start: String,
    pub end: String,
    pub active_seconds: u64,
    pub keys: u64,
    pub clicks: u64,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct ActivityReport {
    pub active_seconds: u64,
    pub active_minutes: u64,
    pub keys_per_active_minute: f64,
    pub hourly: Vec<ActivityPoint>,
    pub daily: Vec<ActivityPoint>,
    pub apps: Vec<AppActivity>,
    pub sessions: Vec<Session>,
    pub session_count: usize,
    pub longest_session_seconds: u64,
    pub coverage_start: Option<String>,
}
pub fn validate_range(start: &str, end: &str) -> Result<(NaiveDate, NaiveDate), String> {
    let a =
        NaiveDate::parse_from_str(start, "%Y-%m-%d").map_err(|_| "开始日期格式应为 YYYY-MM-DD")?;
    let b =
        NaiveDate::parse_from_str(end, "%Y-%m-%d").map_err(|_| "结束日期格式应为 YYYY-MM-DD")?;
    if a > b {
        return Err("开始日期不能晚于结束日期".into());
    }
    if (b - a).num_days() > 365 {
        return Err("单次查询最多支持 366 天".into());
    }
    Ok((a, b))
}
pub fn merge_pending(
    rows: Vec<Bucket>,
    pending: &BTreeMap<(i64, Arc<str>), Bucket>,
    start: &str,
    end: &str,
) -> Vec<Bucket> {
    // Consume each row's app string into the Arc key instead of cloning it
    // twice (once for the key, once left behind in the moved Bucket).
    let mut merged: BTreeMap<(i64, Arc<str>), Bucket> = rows
        .into_iter()
        .map(|mut r| {
            let app: Arc<str> = Arc::from(std::mem::take(&mut r.app));
            ((r.minute, Arc::clone(&app)), r)
        })
        .collect();
    for (key, b) in pending
        .iter()
        .filter(|(_, b)| b.date.as_str() >= start && b.date.as_str() <= end)
    {
        merged
            .entry(key.clone())
            .and_modify(|r| r.merge(b))
            .or_insert_with(|| b.clone());
    }
    merged.into_values().collect()
}
pub fn summarize(rows: &[Bucket], coverage_start: Option<String>) -> ActivityReport {
    let mut minutes: BTreeMap<i64, Bucket> = BTreeMap::new();
    let mut apps: HashMap<String, AppActivity> = HashMap::new();
    for b in rows {
        minutes
            .entry(b.minute)
            .and_modify(|r| r.merge(b))
            .or_insert_with(|| b.clone());
        let a = apps.entry(b.app.clone()).or_insert_with(|| AppActivity {
            app: b.app.clone(),
            ..Default::default()
        });
        a.keys += b.keys;
        a.clicks += b.clicks;
        a.scrolls += b.scrolls;
        a.active_seconds += u64::from(b.active_mask.count_ones());
    }
    let mut hourly: Vec<_> = (0..24)
        .map(|h| ActivityPoint {
            label: format!("{:02}:00", h),
            ..Default::default()
        })
        .collect();
    let mut daily: BTreeMap<String, ActivityPoint> = BTreeMap::new();
    let mut sessions: Vec<Session> = Vec::new();
    let mut last_minute = None;
    let mut active_seconds = 0;
    let mut keys = 0;
    for (minute, b) in &minutes {
        let sec = u64::from(b.active_mask.count_ones());
        active_seconds += sec;
        keys += b.keys;
        // One timestamp conversion per minute bucket, reused for both the
        // hourly bin and the session label (the old code converted twice).
        let local_minute = Local.timestamp_opt(*minute, 0).single();
        let hour = local_minute.map(|t| t.hour() as usize).unwrap_or(0);
        for p in [
            &mut hourly[hour],
            daily
                .entry(b.date.clone())
                .or_insert_with(|| ActivityPoint {
                    label: b.date.clone(),
                    ..Default::default()
                }),
        ] {
            p.keys += b.keys;
            p.clicks += b.clicks;
            p.scrolls += b.scrolls;
            p.active_seconds += sec;
        }
        let stamp = local_minute.map(|t| t.to_rfc3339()).unwrap_or_default();
        // A five-minute gap ends an input session. This is NOT foreground app usage time.
        if last_minute.map(|prev| minute - prev >= 300).unwrap_or(true) {
            sessions.push(Session {
                start: stamp.clone(),
                end: stamp.clone(),
                ..Default::default()
            });
        }
        if let Some(s) = sessions.last_mut() {
            s.end = stamp;
            s.active_seconds += sec;
            s.keys += b.keys;
            s.clicks += b.clicks;
        }
        last_minute = Some(*minute);
    }
    let mut apps: Vec<_> = apps.into_values().collect();
    apps.sort_by(|a, b| {
        (b.keys + b.clicks)
            .cmp(&(a.keys + a.clicks))
            .then(a.app.cmp(&b.app))
    });
    let session_count = sessions.len();
    let longest_session_seconds = sessions.iter().map(|s| s.active_seconds).max().unwrap_or(0);
    sessions.reverse();
    sessions.truncate(30);
    ActivityReport {
        active_seconds,
        active_minutes: minutes.len() as u64,
        keys_per_active_minute: if minutes.is_empty() {
            0.0
        } else {
            keys as f64 / minutes.len() as f64
        },
        hourly,
        daily: daily.into_values().collect(),
        apps,
        sessions,
        session_count,
        longest_session_seconds,
        coverage_start,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn row(minute: i64, app: &str, mask: u64) -> Bucket {
        Bucket {
            minute,
            date: "2026-11-28".into(),
            app: app.into(),
            keys: 2,
            active_mask: mask,
            ..Default::default()
        }
    }
    #[test]
    fn active_seconds_are_deduplicated_across_apps() {
        let r = summarize(&[row(0, "a", 3), row(0, "b", 6)], None);
        assert_eq!(r.active_seconds, 3);
        assert_eq!(r.active_minutes, 1);
        assert_eq!(r.keys_per_active_minute, 4.0);
    }
    #[test]
    fn sessions_split_after_five_minutes() {
        let r = summarize(&[row(0, "a", 1), row(60, "a", 1), row(360, "a", 1)], None);
        assert_eq!(r.session_count, 2);
        assert_eq!(r.longest_session_seconds, 2);
    }
    #[test]
    fn pending_flush_is_atomic_and_masks_union() {
        let mut s = ActivityStore::open(std::path::Path::new(":memory:")).unwrap();
        let p = BTreeMap::from([((0, "a".into()), row(0, "a", 3))]);
        s.flush(&p).unwrap();
        s.flush(&p).unwrap();
        let r = s.range("2026-11-28", "2026-11-28").unwrap();
        assert_eq!(r[0].keys, 4);
        assert_eq!(r[0].active_mask, 3);
    }
    #[test]
    fn invalid_ranges_are_rejected() {
        assert!(validate_range("2026-12-01", "2026-11-01").is_err());
        assert!(validate_range("bad", "2026-11-01").is_err());
        assert!(validate_range("2020-01-01", "2026-11-01").is_err());
    }
    #[test]
    fn pending_merges_without_double_counting() {
        let p = BTreeMap::from([((0, "a".into()), row(0, "a", 6))]);
        let r = merge_pending(vec![row(0, "a", 3)], &p, "2026-11-28", "2026-11-28");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].keys, 4);
        assert_eq!(r[0].active_mask, 7);
    }
}
