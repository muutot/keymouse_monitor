use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::sync::watch;

use crate::config::{DatabaseConfig, FallbackConfig, FallbackSyncMode, MongoConfig, SqliteConfig};
use crate::{terror, tinfo, twarn};

mod mongodb;
mod sqlite;

use self::mongodb::MongoBackend;
use self::sqlite::SqliteBackend;

pub(crate) fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = std::fmt::Write::write_fmt(&mut *out, format_args!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub(crate) fn update_export_progress(
    progress: &ExportProgress,
    current: u64,
    total: u64,
    last_pct: &mut i32,
) -> i32 {
    let pct = if total > 0 {
        (current
            .checked_mul(100)
            .and_then(|v| v.checked_div(total))
            .unwrap_or(0)) as i32
    } else {
        0
    };
    if pct != *last_pct {
        progress.current.store(current, Ordering::Relaxed);
        progress.notify(current, total, false);
        *last_pct = pct;
    }
    pct
}

pub struct ExportProgress {
    pub total: AtomicU64,
    pub current: AtomicU64,
    pub done: AtomicBool,
    /// Event-driven progress sink. When present, progress changes are pushed
    /// directly to subscribers instead of being polled by a timer.
    sink: Option<watch::Sender<Option<(u64, u64, bool)>>>,
}

impl ExportProgress {
    pub fn new() -> Self {
        Self::with_sink(None)
    }

    /// Attach a watch sender so every progress change is pushed to SSE clients.
    pub fn with_sink(sink: Option<watch::Sender<Option<(u64, u64, bool)>>>) -> Self {
        Self {
            total: AtomicU64::new(0),
            current: AtomicU64::new(0),
            done: AtomicBool::new(false),
            sink,
        }
    }

    fn notify(&self, current: u64, total: u64, done: bool) {
        if let Some(tx) = &self.sink {
            let _ = tx.send(Some((current, total, done)));
        }
    }

    /// Publish the initial total; the export loop pushes subsequent updates.
    pub fn set_total(&self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
        self.notify(0, total, false);
    }

    /// Push an absolute progress value (used by backends that iterate docs).
    pub fn update_current(&self, current: u64) {
        self.current.store(current, Ordering::Relaxed);
        let total = self.total.load(Ordering::Relaxed);
        self.notify(current, total, false);
    }

    /// Mark the export finished and push the completion sentinel.
    pub fn finish(&self) {
        self.done.store(true, Ordering::Relaxed);
        let total = self.total.load(Ordering::Relaxed);
        self.notify(total, total, true);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BackendType {
    Sqlite,
    MongoDb,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ImportMode {
    Overwrite,
    Merge,
}

impl ImportMode {
    /// Parse the `mode` query parameter. Unknown values are rejected instead
    /// of silently defaulting to Overwrite (the destructive mode).
    pub fn from_str(s: &str) -> Result<Self, String> {
        match s.to_lowercase().as_str() {
            "overwrite" => Ok(ImportMode::Overwrite),
            "merge" | "\u{53e0}\u{52a0}" => Ok(ImportMode::Merge),
            other => Err(format!(
                "Invalid import mode '{}', use 'overwrite' or 'merge'.",
                other
            )),
        }
    }
}

impl BackendType {
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "mongodb" | "mongo" => BackendType::MongoDb,
            _ => BackendType::Sqlite,
        }
    }
}

pub trait DatabaseBackend: Send {
    fn get_stats_for_day(&self, date_str: &str) -> Result<HashMap<String, u64>, String>;
    fn get_stats_for_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, u64>, String>;
    /// Per-day stats in one call, used to fold live (unflushed) deltas without
    /// issuing one query per day. Default keeps other backends working.
    fn get_stats_by_day(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, HashMap<String, u64>>, String> {
        let mut out = HashMap::new();
        for date in self.get_dates()? {
            if date.as_str() >= start_date && date.as_str() <= end_date {
                out.insert(date.clone(), self.get_stats_for_day(&date)?);
            }
        }
        Ok(out)
    }
    /// Per-day total counts for a date range, sorted ascending by date.
    /// Used by the frontend trend chart. Returns `(date, total)`.
    fn get_daily_totals(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<(String, u64)>, String> {
        let _ = start_date;
        let _ = end_date;
        Ok(Vec::new())
    }
    fn upsert_day_stats(&self, date_str: &str, data: &HashMap<String, u64>) -> Result<(), String>;
    fn merge_incremental_stats(
        &self,
        date_str: &str,
        data: &HashMap<String, u64>,
    ) -> Result<(), String>;
    /// Persist the daily peak keys-per-second and clicks-per-second for a
    /// date. Peak values are monotonic per day, so this replaces (not adds).
    fn upsert_daily_summary(
        &self,
        date_str: &str,
        peak_kps: u64,
        peak_cps: u64,
    ) -> Result<(), String>;
    /// Load the daily peak (kps, cps) for a date, if recorded.
    fn get_daily_summary(&self, _date_str: &str) -> Result<Option<(u64, u64)>, String> {
        Ok(None)
    }
    /// Per-day peak KPS/CPS for a date range, sorted ascending by date.
    /// Used by the stats page. Returns `(date, peak_kps, peak_cps)`.
    fn get_daily_summary_range(
        &self,
        _start_date: &str,
        _end_date: &str,
    ) -> Result<Vec<(String, u64, u64)>, String> {
        Ok(Vec::new())
    }
    /// Persist the per-app (keys, clicks) cumulative for a date. The map is
    /// the full-day value (not a delta), so backends replace rather than add.
    fn upsert_daily_app_stats(
        &self,
        _date_str: &str,
        _app_stats: &HashMap<String, (u64, u64)>,
    ) -> Result<(), String> {
        Ok(())
    }
    /// Aggregate per-app (keys, clicks) across a date range, summed per app.
    /// Used by the stats page "top apps" ranking.
    fn get_daily_app_stats_range(
        &self,
        _start_date: &str,
        _end_date: &str,
    ) -> Result<HashMap<String, (u64, u64)>, String> {
        Ok(HashMap::new())
    }
    /// Per-day per-app stats in one call (see `get_stats_by_day`).
    fn get_daily_app_stats_by_day(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, HashMap<String, (u64, u64)>>, String> {
        let mut out = HashMap::new();
        for date in self.get_dates()? {
            if date.as_str() >= start_date && date.as_str() <= end_date {
                let mut m = HashMap::new();
                for (app, counts) in self.get_daily_app_stats_range(&date, &date)? {
                    m.insert(app, counts);
                }
                out.insert(date, m);
            }
        }
        Ok(out)
    }
    fn export_to_json(
        &self,
        format: &str,
        start_date: Option<&str>,
        end_date: Option<&str>,
        progress: &ExportProgress,
    ) -> Result<String, String>;
    fn import_from_json(&mut self, json_str: &str, mode: ImportMode) -> Result<(), String>;
    fn try_ping(&self) -> Result<(), String>;
    fn backend_type(&self) -> BackendType;
    /// Get distinct dates that have data (used for fallback/backup sync).
    fn get_dates(&self) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// Delete all data (used after syncing fallback to primary).
    fn clear_all(&self) -> Result<(), String> {
        Ok(())
    }
}

pub struct Database {
    inner: Box<dyn DatabaseBackend>,
    fallback: Option<Box<dyn DatabaseBackend>>,
    sync_mode: FallbackSyncMode,
    disconnected: bool,
    /// Dates modified while backup was offline; synced on reconnect.
    dirty_dates: HashSet<String>,
}

impl Database {
    pub fn new_sqlite(cfg: &SqliteConfig, mongo_cfg: Option<&MongoConfig>) -> Self {
        let (fallback, sync_mode) = cfg
            .backup
            .as_ref()
            .filter(|b| b.enable)
            .and_then(|b| match b.target.to_lowercase().as_str() {
                "mongodb" => mongo_cfg.map(|mc| {
                    let backend: Box<dyn DatabaseBackend> = Box::new(MongoBackend::new(mc));
                    (Some(backend), b.sync_mode.clone())
                }),
                other => {
                    twarn!(
                        "database",
                        "Unsupported backup target '{}', skipping backup",
                        other
                    );
                    None
                }
            })
            .unwrap_or((None, FallbackSyncMode::Immediate));

        Database {
            inner: Box::new(SqliteBackend::new(cfg)),
            fallback,
            sync_mode,
            disconnected: false,
            dirty_dates: HashSet::new(),
        }
    }

    fn new_mongodb_with_fallback(
        mongo_cfg: &MongoConfig,
        fallback_cfg: Option<&FallbackConfig>,
    ) -> Self {
        let backend = Box::new(MongoBackend::new(mongo_cfg));
        let (fallback, sync_mode) = fallback_cfg
            .filter(|f| f.enable)
            .map(|f| {
                let sqlite_cfg = SqliteConfig {
                    path: f.path.clone(),
                    table: f.table.clone(),
                    backup: None,
                };
                let fb: Box<dyn DatabaseBackend> = Box::new(SqliteBackend::new(&sqlite_cfg));
                (Some(fb), f.sync_mode.clone())
            })
            .unwrap_or((None, FallbackSyncMode::Immediate));

        Database {
            inner: backend,
            fallback,
            sync_mode,
            disconnected: false,
            dirty_dates: HashSet::new(),
        }
    }

    pub fn connect(db_cfg: &DatabaseConfig) -> Self {
        let mut db = match BackendType::from_str(&db_cfg.backend) {
            BackendType::Sqlite => Self::new_sqlite(&db_cfg.sqlite, Some(&db_cfg.mongodb)),
            BackendType::MongoDb => {
                Self::new_mongodb_with_fallback(&db_cfg.mongodb, db_cfg.mongodb.fallback.as_ref())
            }
        };
        db.maybe_initial_sync(db_cfg);
        db
    }

    /// Full sync all primary data to backup on startup if `sync_on_start` is enabled.
    /// Used when switching to a new backup instance that already has data.
    fn maybe_initial_sync(&mut self, db_cfg: &DatabaseConfig) {
        let Some(backup) = db_cfg.sqlite.backup.as_ref() else {
            return;
        };
        if !backup.enable || !backup.sync_on_start {
            return;
        }
        if self.fallback.is_none() {
            tinfo!(
                "database",
                "sync_on_start set but no backup configured, skipping"
            );
            return;
        }
        tinfo!(
            "database",
            "Initial sync: pushing all data to backup ({})...",
            backup.target
        );
        let dates = match self.inner.get_dates() {
            Ok(d) => d,
            Err(e) => {
                twarn!("database", "Initial sync: failed to read dates: {}", e);
                return;
            }
        };
        let mut total = 0usize;
        for date in &dates {
            if let Ok(data) = self.inner.get_stats_for_day(date) {
                if !data.is_empty() {
                    if let Some(ref fb) = self.fallback {
                        if let Err(e) = fb.upsert_day_stats(date, &data) {
                            twarn!("database", "Initial sync failed for {}: {}", date, e);
                            return;
                        }
                        total += data.len();
                    }
                }
            }
        }
        tinfo!(
            "database",
            "Initial sync complete: synced {} keys across {} dates",
            total,
            dates.len()
        );
    }

    pub fn new(db_file: &str) -> Self {
        Self::new_sqlite(
            &SqliteConfig {
                path: db_file.to_string(),
                table: "daily_stats".to_string(),
                backup: None,
            },
            None,
        )
    }

    /// Try primary; on failure write to fallback and mark disconnected.
    /// When SQLite is primary and MongoDB is backup, always writes to both.
    /// `date` records which day was modified so reconnect sync is incremental.
    /// Returns `Err` only when the data did NOT reach any backend.
    fn write_with_fallback<F>(
        &mut self,
        op_name: &str,
        date: Option<&str>,
        primary: F,
    ) -> Result<(), String>
    where
        F: Fn(&dyn DatabaseBackend) -> Result<(), String>,
    {
        let is_backup_mode =
            self.inner.backend_type() == BackendType::Sqlite && self.fallback.is_some();

        if is_backup_mode {
            // Backup mode: SQLite primary + MongoDB backup (best-effort).
            // Per this function's contract, Err means the data reached NO
            // backend. A backup failure alone must NOT be reported as Err:
            // the primary already has the data, so marking dirty/disconnected
            // for a later sync is enough and avoids a false save-error banner.
            let primary_result = primary(self.inner.as_ref());
            if let Err(e) = &primary_result {
                twarn!("database", "Primary {} failed: {}", op_name, e);
            }
            if let Some(ref fb) = self.fallback {
                if let Err(e) = primary(fb.as_ref()) {
                    if !self.disconnected {
                        self.disconnected = true;
                        twarn!("database", "Backup {} failed: {}", op_name, e);
                    }
                    if let Some(d) = date {
                        self.dirty_dates.insert(d.to_string());
                    }
                } else if self.disconnected && primary_result.is_ok() {
                    self.on_reconnect();
                }
            }
            primary_result
        } else {
            // Fallback mode: try primary (MongoDB), fallback to secondary (SQLite) on failure
            match primary(self.inner.as_ref()) {
                Ok(()) => {
                    if self.disconnected {
                        self.on_reconnect();
                    }
                    Ok(())
                }
                Err(e) => {
                    if !self.disconnected {
                        self.disconnected = true;
                        twarn!("database", "Primary {} failed: {}", op_name, e);
                    }
                    if let Some(ref fb) = self.fallback {
                        twarn!("database", "Falling back to local SQLite for {}", op_name);
                        match primary(fb.as_ref()) {
                            Ok(()) => Ok(()),
                            Err(e2) => {
                                terror!("database", "Fallback {} also failed: {}", op_name, e2);
                                Err(e2)
                            }
                        }
                    } else {
                        Err(e)
                    }
                }
            }
        }
    }

    fn read_checked<T>(
        &self,
        query: impl Fn(&dyn DatabaseBackend) -> Result<T, String>,
    ) -> Result<T, String> {
        query(self.inner.as_ref()).or_else(|error| {
            if let Some(fallback) = &self.fallback {
                query(fallback.as_ref()).map_err(|e| format!("Primary: {}; fallback: {}", error, e))
            } else {
                Err(error)
            }
        })
    }
    pub fn dates_checked(&self) -> Result<Vec<String>, String> {
        self.read_checked(|b| b.get_dates())
    }
    pub fn export_checked(&self) -> Result<String, String> {
        self.read_checked(|b| b.export_to_json("nested", None, None, &ExportProgress::new()))
    }
    pub fn stats_day_checked(&self, date: &str) -> Result<HashMap<String, u64>, String> {
        self.read_checked(|b| b.get_stats_for_day(date))
    }
    pub fn stats_range_checked(
        &self,
        start: &str,
        end: &str,
    ) -> Result<HashMap<String, u64>, String> {
        self.read_checked(|b| b.get_stats_for_range(start, end))
    }
    pub fn stats_by_day_checked(
        &self,
        start: &str,
        end: &str,
    ) -> Result<HashMap<String, HashMap<String, u64>>, String> {
        self.read_checked(|b| b.get_stats_by_day(start, end))
    }
    pub fn apps_by_day_checked(
        &self,
        start: &str,
        end: &str,
    ) -> Result<HashMap<String, HashMap<String, (u64, u64)>>, String> {
        self.read_checked(|b| b.get_daily_app_stats_by_day(start, end))
    }
    pub fn totals_checked(&self, start: &str, end: &str) -> Result<Vec<(String, u64)>, String> {
        self.read_checked(|b| b.get_daily_totals(start, end))
    }
    pub fn apps_checked(
        &self,
        start: &str,
        end: &str,
    ) -> Result<HashMap<String, (u64, u64)>, String> {
        self.read_checked(|b| b.get_daily_app_stats_range(start, end))
    }
    pub fn peaks_checked(&self, start: &str, end: &str) -> Result<Vec<(String, u64, u64)>, String> {
        self.read_checked(|b| b.get_daily_summary_range(start, end))
    }
    fn read_with_fallback<F, T>(&self, op_name: &str, primary: F) -> T
    where
        F: Fn(&dyn DatabaseBackend) -> Result<T, String>,
        T: Default,
    {
        match primary(self.inner.as_ref()) {
            Ok(v) => v,
            Err(e) => {
                twarn!("database", "Primary {} failed: {}", op_name, e);
                if let Some(ref fb) = self.fallback {
                    twarn!("database", "Reading from fallback for {}", op_name);
                    primary(fb.as_ref()).unwrap_or_default()
                } else {
                    T::default()
                }
            }
        }
    }

    fn on_reconnect(&mut self) {
        tinfo!("database", "Primary reconnected");
        self.disconnected = false;
        if !matches!(self.sync_mode, FallbackSyncMode::Immediate) {
            return;
        }
        match self.inner.backend_type() {
            BackendType::Sqlite => {
                // Take dirty dates before borrowing fallback to satisfy borrow checker
                let dirty = std::mem::take(&mut self.dirty_dates);
                if dirty.is_empty() {
                    return;
                }
                tinfo!(
                    "database",
                    "Syncing {} dirty dates to backup...",
                    dirty.len()
                );
                if let Some(ref fb) = self.fallback {
                    let mut total = 0usize;
                    for date in &dirty {
                        if let Ok(data) = self.inner.get_stats_for_day(date) {
                            if !data.is_empty() {
                                if let Err(e) = fb.upsert_day_stats(date, &data) {
                                    twarn!("database", "Backup sync failed for {}: {}", date, e);
                                    return;
                                }
                                total += data.len();
                            }
                        }
                    }
                    tinfo!(
                        "database",
                        "Backup sync complete: synced {} keys across {} dates",
                        total,
                        dirty.len()
                    );
                }
            }
            BackendType::MongoDb => {
                if let Some(ref fb) = self.fallback {
                    tinfo!("database", "Syncing fallback data to primary...");
                    let dates = match fb.get_dates() {
                        Ok(d) => d,
                        Err(e) => {
                            twarn!("database", "Failed to read dates from fallback: {}", e);
                            return;
                        }
                    };
                    let mut total = 0usize;
                    for date in &dates {
                        if let Ok(data) = fb.get_stats_for_day(date) {
                            if !data.is_empty() {
                                if let Err(e) = self.inner.upsert_day_stats(date, &data) {
                                    twarn!("database", "Sync failed for {}: {}", date, e);
                                    return;
                                }
                                total += data.len();
                            }
                        }
                    }
                    tinfo!(
                        "database",
                        "Sync complete: synced {} keys across {} dates",
                        total,
                        dates.len()
                    );
                    let _ = fb.clear_all();
                }
            }
        }
    }

    /// Attempt to reconnect the primary/backup and sync data.
    /// Returns true if reconnection and sync succeeded.
    pub fn try_reconnect(&mut self) -> bool {
        if !self.disconnected {
            return true;
        }
        match self.inner.backend_type() {
            BackendType::Sqlite => {
                // SQLite primary: reconnect backup (MongoDB)
                if let Some(ref fb) = self.fallback {
                    match fb.try_ping() {
                        Ok(()) => {
                            self.on_reconnect();
                            true
                        }
                        Err(e) => {
                            twarn!("database", "Backup reconnect ping failed: {}", e);
                            false
                        }
                    }
                } else {
                    true // no fallback, nothing to reconnect
                }
            }
            BackendType::MongoDb => {
                // MongoDB primary: reconnect primary
                match self.inner.try_ping() {
                    Ok(()) => {
                        self.on_reconnect();
                        true
                    }
                    Err(e) => {
                        twarn!("database", "Reconnect ping failed: {}", e);
                        false
                    }
                }
            }
        }
    }

    pub fn get_stats_for_day(&self, date_str: &str) -> HashMap<String, u64> {
        self.read_with_fallback("get_stats_for_day", |b| b.get_stats_for_day(date_str))
    }

    pub fn get_stats_for_range(&self, start_date: &str, end_date: &str) -> HashMap<String, u64> {
        self.read_with_fallback("get_stats_for_range", |b| {
            b.get_stats_for_range(start_date, end_date)
        })
    }

    pub fn get_daily_totals(&self, start_date: &str, end_date: &str) -> Vec<(String, u64)> {
        self.read_with_fallback("get_daily_totals", |b| {
            b.get_daily_totals(start_date, end_date)
        })
    }

    pub fn upsert_day_stats(
        &mut self,
        date_str: &str,
        data: &HashMap<String, u64>,
    ) -> Result<(), String> {
        self.write_with_fallback("upsert_day_stats", Some(date_str), |b| {
            b.upsert_day_stats(date_str, data)
        })
    }

    pub fn merge_incremental_stats(
        &mut self,
        date_str: &str,
        data: &HashMap<String, u64>,
    ) -> Result<(), String> {
        self.write_with_fallback("merge_incremental_stats", Some(date_str), |b| {
            b.merge_incremental_stats(date_str, data)
        })
    }

    pub fn upsert_daily_summary(
        &mut self,
        date_str: &str,
        peak_kps: u64,
        peak_cps: u64,
    ) -> Result<(), String> {
        self.write_with_fallback("upsert_daily_summary", Some(date_str), |b| {
            b.upsert_daily_summary(date_str, peak_kps, peak_cps)
        })
    }

    pub fn get_daily_summary(&self, date_str: &str) -> Option<(u64, u64)> {
        self.read_with_fallback("get_daily_summary", |b| b.get_daily_summary(date_str))
    }

    pub fn get_daily_summary_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Vec<(String, u64, u64)> {
        self.read_with_fallback("get_daily_summary_range", |b| {
            b.get_daily_summary_range(start_date, end_date)
        })
    }

    pub fn upsert_daily_app_stats(
        &mut self,
        date_str: &str,
        app_stats: &HashMap<String, (u64, u64)>,
    ) -> Result<(), String> {
        self.write_with_fallback("upsert_daily_app_stats", Some(date_str), |b| {
            b.upsert_daily_app_stats(date_str, app_stats)
        })
    }

    pub fn get_daily_app_stats_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> HashMap<String, (u64, u64)> {
        self.read_with_fallback("get_daily_app_stats_range", |b| {
            b.get_daily_app_stats_range(start_date, end_date)
        })
    }

    pub fn export_to_json(
        &self,
        format: &str,
        start: Option<&str>,
        end: Option<&str>,
        progress: &ExportProgress,
    ) -> String {
        self.read_with_fallback("export_to_json", |b| {
            b.export_to_json(format, start, end, progress)
        })
    }

    pub fn import_from_json(&mut self, json_str: &str, mode: ImportMode) -> Result<(), String> {
        // Parse once here so callers that already hold a `Value` can pass the
        // dates explicitly and skip this parse entirely.
        let dates = Self::dates_from_import_json(json_str);
        self.import_from_json_with_dates(json_str, mode, dates)
    }

    /// Extract affected dates from import JSON (nested or flat layout).
    pub fn dates_from_import_json(json_str: &str) -> Vec<String> {
        serde_json::from_str::<serde_json::Value>(json_str)
            .ok()
            .and_then(|v| {
                v.get("records").and_then(|r| match r {
                    serde_json::Value::Object(obj) => Some(obj.keys().cloned().collect()),
                    serde_json::Value::Array(arr) => Some(
                        arr.iter()
                            .filter_map(|it| {
                                it.get("date").and_then(|d| d.as_str().map(String::from))
                            })
                            .collect(),
                    ),
                    _ => None,
                })
            })
            .unwrap_or_default()
    }

    pub fn import_from_json_with_dates(
        &mut self,
        json_str: &str,
        mode: ImportMode,
        dates: Vec<String>,
    ) -> Result<(), String> {
        self.inner.import_from_json(json_str, mode)?;

        // Mirror the import into the fallback/backup so a later failover does
        // not silently lose the imported history, and mark the affected dates
        // dirty so reconnect sync covers them.
        if let Some(ref mut fb) = self.fallback {
            if let Err(e) = fb.import_from_json(json_str, mode) {
                twarn!("database", "Backup import failed: {}", e);
                self.disconnected = true;
            }
        }
        self.dirty_dates.extend(dates);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_mode_rejects_unknown_values() {
        assert_eq!(ImportMode::from_str("overwrite"), Ok(ImportMode::Overwrite));
        assert_eq!(
            ImportMode::from_str("\u{53e0}\u{52a0}"),
            Ok(ImportMode::Merge)
        );
        assert_eq!(
            ImportMode::from_str("\u{53e0}\u{52a0}"),
            Ok(ImportMode::Merge)
        );
        // A typo must NOT silently become the destructive Overwrite mode.
        assert!(ImportMode::from_str("mergr").is_err());
        assert!(ImportMode::from_str("").is_err());
    }

    #[test]
    fn import_without_fallback_still_succeeds() {
        let mut db = Database::new(":memory:");
        let json = r#"{"records":{"2024-01-01":{"a":5}}}"#;
        db.import_from_json(json, ImportMode::Overwrite).unwrap();
        assert_eq!(db.get_stats_for_day("2024-01-01").get("a"), Some(&5));
    }
}
