use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::Instant;

use rusqlite::Connection;

use crate::{config::SqliteConfig, tdebug, tinfo, twarn};
use keymouse_common::slots::{label_to_slot, slot_to_label, column_name};

use super::{
    update_export_progress, write_json_str, BackendType, DatabaseBackend, ExportProgress, ImportMode,
};

fn validate_identifier(name: &str, label: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err(format!("SQLite {} must not be empty", label));
    }
    if name.len() > 64 {
        return Err(format!("SQLite {} '{}' exceeds 64 characters", label, name));
    }
    let Some(first) = name.chars().next() else {
        return Err(format!("SQLite {} '{}' has no characters", label, name));
    };
    if !first.is_ascii_alphabetic() && first != '_' {
        return Err(format!(
            "SQLite {} '{}' must start with a letter or underscore",
            label, name
        ));
    }
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() && c != '_' {
            return Err(format!(
                "SQLite {} '{}' contains invalid character '{}'",
                label, name, c
            ));
        }
    }
    Ok(())
}

fn validate_count(v: i64) -> Option<u64> {
    if v >= 0 {
        Some(v as u64)
    } else {
        None
    }
}

fn validate_date(date: &str) -> Result<(), String> {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map_err(|_| format!("Invalid date '{}': expected YYYY-MM-DD format", date))?;
    Ok(())
}

pub struct SqliteBackend {
    conn: Connection,
    pub(crate) table_name: String,
    /// Slots that currently have a physical `cN` column in the table. Kept in
    /// sync lazily via [`SqliteBackend::ensure_columns`].
    known_columns: RefCell<HashSet<u32>>,
}

impl SqliteBackend {
    pub fn new(cfg: &SqliteConfig) -> Self {
        validate_identifier(&cfg.table, "table name").unwrap_or_else(|e| panic!("{}", e));
        let conn = Connection::open(&cfg.path).expect("Failed to open database");
        conn.execute_batch("PRAGMA journal_mode=WAL")
            .expect("Failed to set WAL mode");
        conn.execute_batch("PRAGMA synchronous=NORMAL")
            .expect("Failed to set synchronous mode");
        let table_name = cfg.table.clone();
        let backend = Self {
            conn,
            table_name,
            known_columns: RefCell::new(HashSet::new()),
        };
        backend.init_db();
        backend
    }

    /// Column names of the main stats table (in declared order).
    fn table_columns(&self) -> Vec<String> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("PRAGMA table_info({})", self.table_name))
            .expect("Failed to prepare pragma");
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .expect("Failed to query pragma")
            .filter_map(|r| r.ok())
            .collect();
        cols
    }

    /// Ordered list of physical `c{N}` slot columns, in table-definition order.
    /// Used as the single source of truth for reading wide rows by index.
    fn slot_columns(&self) -> Vec<u32> {
        self.table_columns()
            .into_iter()
            .filter_map(|c| c.strip_prefix('c').and_then(|r| r.parse::<u32>().ok()))
            .collect()
    }

    fn create_wide_table(&self) {
        let sql = format!("CREATE TABLE IF NOT EXISTS {} (date TEXT PRIMARY KEY)", self.table_name);
        self.conn
            .execute_batch(&sql)
            .expect("Failed to create wide table");
    }

    fn init_db(&self) {
        tinfo!("sqlite", "Checking database table structure...");

        let exists: bool = {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT COUNT(*) FROM sqlite_master \
                     WHERE type='table' AND name=?1",
                )
                .expect("Failed to prepare schema check");
            stmt.query_row([&self.table_name], |row| row.get::<_, i64>(0))
                .unwrap_or(0)
                > 0
        };

        if !exists {
            self.create_wide_table();
        } else {
            let cols = self.table_columns();
            if cols.contains(&"data".to_string()) {
                tinfo!("sqlite", "Migrating old nested format to wide format...");
                self.migrate_nested_to_wide();
            } else if cols.contains(&"key".to_string()) && cols.contains(&"count".to_string()) {
                tinfo!("sqlite", "Migrating old long-table format to wide format...");
                self.migrate_long_to_wide();
            }
            // Otherwise the table is already wide (has `date`, maybe cN columns).
        }

        self.load_known_columns();
        self.init_summary_table();
        self.init_app_stats_table();
        tinfo!("sqlite", "Database initialization complete.");
    }

    /// Populate `known_columns` from the physical table schema.
    fn load_known_columns(&self) {
        let mut set = self.known_columns.borrow_mut();
        set.clear();
        for c in self.table_columns() {
            if let Some(rest) = c.strip_prefix('c') {
                if let Ok(slot) = rest.parse::<u32>() {
                    set.insert(slot);
                }
            }
        }
    }

    /// Ensure a `cN` column exists for every slot in `slots`. New columns are
    /// appended with `INTEGER NOT NULL DEFAULT 0` so a missing column reads as 0.
    fn ensure_columns(&self, slots: &[u32]) {
        let mut to_add: Vec<u32> = Vec::new();
        {
            let set = self.known_columns.borrow();
            for &s in slots {
                if !set.contains(&s) {
                    to_add.push(s);
                }
            }
        }
        if to_add.is_empty() {
            return;
        }
        let mut set = self.known_columns.borrow_mut();
        for s in to_add {
            let col = column_name(s);
            let sql = format!(
                "ALTER TABLE {} ADD COLUMN {} INTEGER NOT NULL DEFAULT 0",
                self.table_name, col
            );
            self.conn
                .execute_batch(&sql)
                .unwrap_or_else(|e| panic!("Failed to add column {}: {}", col, e));
            set.insert(s);
        }
    }

    /// Convert an app-level label map into ordered (slot, count) pairs, dropping
    /// any label that has no slot (should not happen for app-generated labels).
    fn map_to_slots(data: &HashMap<String, u64>) -> Vec<(u32, u64)> {
        let mut out = Vec::with_capacity(data.len());
        for (label, &count) in data {
            match label_to_slot(label) {
                Some(slot) => out.push((slot, count)),
                None => twarn!("sqlite", "Skipping unmappable label '{}'", label),
            }
        }
        out
    }

    /// Read one day's wide row into a label map (only non-zero cells).
    fn read_wide_row(&self, date: &str) -> Result<HashMap<String, u64>, String> {
        let slots = self.slot_columns();
        if slots.is_empty() {
            return Ok(HashMap::new());
        }
        let cols: Vec<String> = slots.iter().map(|s| column_name(*s)).collect();
        let sql = format!(
            "SELECT {} FROM {} WHERE date = ?1",
            cols.join(", "),
            self.table_name
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|e| format!("prepare select row: {e}"))?;
        let rows = stmt
            .query_map([date], |row| {
                let mut out: Vec<(u32, i64)> = Vec::with_capacity(slots.len());
                for (i, &slot) in slots.iter().enumerate() {
                    let v: Option<i64> = row.get(i)?;
                    out.push((slot, v.unwrap_or(0)));
                }
                Ok(out)
            })
            .map_err(|e| format!("query row: {e}"))?;
        let mut map = HashMap::new();
        for r in rows {
            let pairs = r.map_err(|e| format!("row: {e}"))?;
            for (slot, v) in pairs {
                if v > 0 {
                    if let Some(label) = slot_to_label(slot) {
                        map.insert(label, v as u64);
                    }
                }
            }
        }
        Ok(map)
    }

    /// Build a temporary wide table from grouped slot data, then swap it in.
    fn build_wide_table(&self, tmp: &str, by_date: &HashMap<String, HashMap<u32, u64>>) {
        self.conn
            .execute_batch(&format!("CREATE TABLE {} (date TEXT PRIMARY KEY)", tmp))
            .expect("migrate create");
        let mut seen = HashSet::new();
        let mut needed: Vec<u32> = Vec::new();
        for slots in by_date.values() {
            for s in slots.keys() {
                if seen.insert(*s) {
                    needed.push(*s);
                }
            }
        }
        for slot in needed {
            let col = column_name(slot);
            self.conn
                .execute_batch(&format!(
                    "ALTER TABLE {} ADD COLUMN {} INTEGER NOT NULL DEFAULT 0",
                    tmp, col
                ))
                .expect("migrate add col");
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .expect("migrate tx");
        for (date, slots) in by_date {
            let cols: Vec<String> = slots.keys().map(|s| column_name(*s)).collect();
            let col_list = cols.join(", ");
            let placeholders: Vec<String> = (0..slots.len()).map(|i| format!("?{}", i + 2)).collect();
            let sql = format!(
                "INSERT INTO {} (date, {}) VALUES (?1, {})",
                tmp,
                col_list,
                placeholders.join(", ")
            );
            let mut stmt = tx
                .prepare_cached(&sql)
                .expect("migrate insert prep");
            let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
                Vec::with_capacity(slots.len() + 1);
            params.push(Box::new(date.clone()));
            for (_, c) in slots {
                params.push(Box::new(*c as i64));
            }
            let params_refs: Vec<&dyn rusqlite::types::ToSql> =
                params.iter().map(|p| p.as_ref()).collect();
            stmt.execute(params_refs.as_slice()).expect("migrate insert");
        }
        tx.commit().expect("migrate commit");
        self.conn
            .execute_batch(&format!(
                "DROP TABLE {}; ALTER TABLE {} RENAME TO {}",
                self.table_name, tmp, self.table_name
            ))
            .expect("migrate swap");
    }

    fn migrate_long_to_wide(&self) {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT date, key, count FROM {}", self.table_name))
            .expect("migrate select");
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
            })
            .expect("migrate query");
        let mut by_date: HashMap<String, HashMap<u32, u64>> = HashMap::new();
        for r in rows {
            let (date, key, count) = r.expect("migrate row");
            if let Some(slot) = label_to_slot(&key) {
                *by_date.entry(date).or_default().entry(slot).or_insert(0) += count.max(0) as u64;
            } else {
                twarn!("sqlite", "Migration (long): skipping unmappable label '{}'", key);
            }
        }
        let tmp = format!("{}_new", self.table_name);
        self.build_wide_table(&tmp, &by_date);
        tinfo!("sqlite", "Migration (long->wide) complete.");
    }

    fn migrate_nested_to_wide(&self) {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT date, data FROM {}", self.table_name))
            .expect("migrate select");
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .expect("migrate query");
        let mut by_date: HashMap<String, HashMap<u32, u64>> = HashMap::new();
        for r in rows {
            let (date, data_json) = r.expect("migrate row");
            if let Ok(map) = serde_json::from_str::<HashMap<String, u64>>(&data_json) {
                for (key, count) in map {
                    if let Some(slot) = label_to_slot(&key) {
                        *by_date
                            .entry(date.clone())
                            .or_default()
                            .entry(slot)
                            .or_insert(0) += count;
                    } else {
                        twarn!("sqlite", "Migration (nested): skipping unmappable label '{}'", key);
                    }
                }
            }
        }
        let tmp = format!("{}_new", self.table_name);
        self.build_wide_table(&tmp, &by_date);
        tinfo!("sqlite", "Migration (nested->wide) complete.");
    }

    /// Name of the per-day peak-summary companion table.
    fn summary_table(&self) -> String {
        format!("{}_summary", self.table_name)
    }

    fn init_summary_table(&self) {
        let summary = self.summary_table();
        let exists: bool = {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT COUNT(*) FROM sqlite_master \
                     WHERE type='table' AND name=?1",
                )
                .expect("Failed to prepare summary schema check");
            stmt.query_row([&summary], |row| row.get::<_, i64>(0))
                .unwrap_or(0)
                > 0
        };
        if exists {
            return;
        }
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (\
             date TEXT PRIMARY KEY, peak_kps INTEGER NOT NULL DEFAULT 0, \
             peak_cps INTEGER NOT NULL DEFAULT 0)",
            summary
        );
        self.conn
            .execute_batch(&sql)
            .expect("Failed to create summary table");
        tinfo!("sqlite", "Created daily summary table '{}'.", summary);
    }

    /// Name of the per-day per-app companion table.
    fn app_stats_table(&self) -> String {
        format!("{}_app", self.table_name)
    }

    fn init_app_stats_table(&self) {
        let app_stats = self.app_stats_table();
        let exists: bool = {
            let mut stmt = self
                .conn
                .prepare_cached(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                )
                .expect("Failed to prepare app-stats schema check");
            stmt.query_row([&app_stats], |row| row.get::<_, i64>(0))
                .unwrap_or(0)
                > 0
        };
        if exists {
            return;
        }
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (date TEXT, app TEXT, keys INTEGER NOT NULL DEFAULT 0, clicks INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (date, app))",
            app_stats
        );
        self.conn
            .execute_batch(&sql)
            .expect("Failed to create app-stats table");
        tinfo!("sqlite", "Created daily app-stats table '{}'.", app_stats);
    }
}

impl DatabaseBackend for SqliteBackend {
    fn backend_type(&self) -> BackendType {
        BackendType::Sqlite
    }

    fn try_ping(&self) -> Result<(), String> {
        self.conn
            .execute_batch("SELECT 1")
            .map_err(|e| format!("sqlite ping: {e}"))
    }

    fn get_stats_for_day(&self, date_str: &str) -> Result<HashMap<String, u64>, String> {
        self.read_wide_row(date_str)
    }

    fn get_stats_for_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, u64>, String> {
        let slots = self.slot_columns();
        if slots.is_empty() {
            return Ok(HashMap::new());
        }
        let sums: Vec<String> = slots.iter().map(|s| format!("SUM({})", column_name(*s))).collect();
        let sql = format!(
            "SELECT {} FROM {} WHERE date BETWEEN ?1 AND ?2",
            sums.join(", "),
            self.table_name
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|e| format!("prepare agg: {e}"))?;
        let row = stmt
            .query_row([start_date, end_date], |row| {
                let mut out: Vec<(u32, i64)> = Vec::with_capacity(slots.len());
                for (i, &slot) in slots.iter().enumerate() {
                    let v: Option<i64> = row.get(i)?;
                    out.push((slot, v.unwrap_or(0)));
                }
                Ok(out)
            })
            .map_err(|e| format!("query agg: {e}"))?;
        let mut map = HashMap::new();
        for (slot, v) in row {
            if v > 0 {
                if let Some(label) = slot_to_label(slot) {
                    map.insert(label, v as u64);
                }
            }
        }
        Ok(map)
    }

    fn get_daily_totals(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<(String, u64)>, String> {
        let slots = self.slot_columns();
        let cols: Vec<String> = std::iter::once("date".to_string())
            .chain(slots.iter().map(|s| column_name(*s)))
            .collect();
        let sql = format!(
            "SELECT {} FROM {} WHERE date BETWEEN ?1 AND ?2 ORDER BY date",
            cols.join(", "),
            self.table_name
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|e| format!("prepare daily totals: {e}"))?;
        let rows = stmt
            .query_map([start_date, end_date], |row| {
                let date: String = row.get(0)?;
                let mut total: i64 = 0;
                for (i, &_slot) in slots.iter().enumerate() {
                    let v: Option<i64> = row.get(i + 1)?;
                    if let Some(v) = v {
                        if v > 0 {
                            total += v;
                        }
                    }
                }
                Ok((date, total.max(0) as u64))
            })
            .map_err(|e| format!("query daily totals: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("row: {e}"))?);
        }
        Ok(out)
    }

    fn upsert_day_stats(&self, date_str: &str, data: &HashMap<String, u64>) -> Result<(), String> {
        let t0 = Instant::now();
        let key_count = data.len();

        if data.is_empty() {
            let delete_sql = format!("DELETE FROM {} WHERE date = ?1", self.table_name);
            self.conn
                .execute(&delete_sql, [date_str])
                .map_err(|e| format!("delete empty: {e}"))?;
            return Ok(());
        }

        let slot_vals = Self::map_to_slots(data);
        if slot_vals.is_empty() {
            let delete_sql = format!("DELETE FROM {} WHERE date = ?1", self.table_name);
            self.conn
                .execute(&delete_sql, [date_str])
                .map_err(|e| format!("delete unmappable: {e}"))?;
            return Ok(());
        }
        self.ensure_columns(&slot_vals.iter().map(|(s, _)| *s).collect::<Vec<_>>());

        // Full-day replace: delete the date row, then insert only the given
        // columns (others default to 0), matching the original long-table
        // upsert semantics.
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("begin tx: {e}"))?;
        let delete_sql = format!("DELETE FROM {} WHERE date = ?1", self.table_name);
        tx.execute(&delete_sql, [date_str])
            .map_err(|e| format!("delete: {e}"))?;

        let cols: Vec<String> = slot_vals.iter().map(|(s, _)| column_name(*s)).collect();
        let col_list = cols.join(", ");
        let placeholders: Vec<String> = (0..slot_vals.len()).map(|i| format!("?{}", i + 2)).collect();
        let upsert_sql = format!(
            "INSERT INTO {} (date, {}) VALUES (?1, {})",
            self.table_name,
            col_list,
            placeholders.join(", ")
        );
        {
            let mut stmt = tx
                .prepare_cached(&upsert_sql)
                .map_err(|e| format!("prepare upsert: {e}"))?;
            let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
                Vec::with_capacity(slot_vals.len() + 1);
            params.push(Box::new(date_str.to_string()));
            for (_, count) in &slot_vals {
                params.push(Box::new(*count as i64));
            }
            let params_refs: Vec<&dyn rusqlite::types::ToSql> =
                params.iter().map(|p| p.as_ref()).collect();
            stmt.execute(params_refs.as_slice())
                .map_err(|e| format!("upsert day stat: {e}"))?;
        }
        tx.commit().map_err(|e| format!("commit: {e}"))?;
        tdebug!(
            "sqlite",
            "upsert_day_stats({}): tx={:?} ({} keys)",
            date_str,
            t0.elapsed(),
            key_count,
        );
        Ok(())
    }

    fn merge_incremental_stats(
        &self,
        date_str: &str,
        data: &HashMap<String, u64>,
    ) -> Result<(), String> {
        let t0 = Instant::now();
        let key_count = data.len();

        if data.is_empty() {
            tdebug!(
                "sqlite",
                "merge_incremental_stats({}): empty, nothing to do",
                date_str
            );
            return Ok(());
        }

        let slot_vals = Self::map_to_slots(data);
        if slot_vals.is_empty() {
            return Ok(());
        }
        self.ensure_columns(&slot_vals.iter().map(|(s, _)| *s).collect::<Vec<_>>());

        // Additive merge: columns not mentioned keep their previous value.
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("begin tx: {e}"))?;
        let cols: Vec<String> = slot_vals.iter().map(|(s, _)| column_name(*s)).collect();
        let col_list = cols.join(", ");
        let placeholders: Vec<String> = (0..slot_vals.len()).map(|i| format!("?{}", i + 2)).collect();
        let set_clause: Vec<String> = cols
            .iter()
            .map(|c| format!("{} = {} + excluded.{}", c, c, c))
            .collect();
        let upsert_sql = format!(
            "INSERT INTO {} (date, {}) VALUES (?1, {}) \
             ON CONFLICT(date) DO UPDATE SET {}",
            self.table_name,
            col_list,
            placeholders.join(", "),
            set_clause.join(", ")
        );
        {
            let mut stmt = tx
                .prepare_cached(&upsert_sql)
                .map_err(|e| format!("prepare inc upsert: {e}"))?;
            let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
                Vec::with_capacity(slot_vals.len() + 1);
            params.push(Box::new(date_str.to_string()));
            for (_, count) in &slot_vals {
                params.push(Box::new(*count as i64));
            }
            let params_refs: Vec<&dyn rusqlite::types::ToSql> =
                params.iter().map(|p| p.as_ref()).collect();
            stmt.execute(params_refs.as_slice())
                .map_err(|e| format!("merge inc stat: {e}"))?;
        }
        tx.commit().map_err(|e| format!("commit: {e}"))?;
        tdebug!(
            "sqlite",
            "merge_incremental_stats({}): tx={:?} ({} keys)",
            date_str,
            t0.elapsed(),
            key_count,
        );
        Ok(())
    }

    fn upsert_daily_summary(
        &self,
        date_str: &str,
        peak_kps: u64,
        peak_cps: u64,
    ) -> Result<(), String> {
        let summary = self.summary_table();
        let sql = format!(
            "INSERT INTO {} (date, peak_kps, peak_cps) VALUES (?1, ?2, ?3) \
             ON CONFLICT(date) DO UPDATE SET \
             peak_kps = MAX(peak_kps, excluded.peak_kps), \
             peak_cps = MAX(peak_cps, excluded.peak_cps)",
            summary
        );
        self.conn
            .execute(&sql, [date_str, &peak_kps.to_string(), &peak_cps.to_string()])
            .map_err(|e| format!("upsert daily summary: {e}"))?;
        Ok(())
    }

    fn get_daily_summary(&self, date_str: &str) -> Result<Option<(u64, u64)>, String> {
        let summary = self.summary_table();
        let sql = format!(
            "SELECT peak_kps, peak_cps FROM {} WHERE date = ?1",
            summary
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|e| format!("prepare summary select: {e}"))?;
        let result = stmt.query_row([date_str], |row| {
            let kps: i64 = row.get(0)?;
            let cps: i64 = row.get(1)?;
            Ok((kps.max(0) as u64, cps.max(0) as u64))
        });
        match result {
            Ok(pair) => Ok(Some(pair)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(format!("query daily summary: {e}")),
        }
    }

    fn get_daily_summary_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<(String, u64, u64)>, String> {
        let summary = self.summary_table();
        let sql = format!(
            "SELECT date, peak_kps, peak_cps FROM {} \
             WHERE date >= ?1 AND date <= ?2 ORDER BY date ASC",
            summary
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|e| format!("prepare summary range: {e}"))?;
        let rows = stmt
            .query_map([start_date, end_date], |row| {
                let date: String = row.get(0)?;
                let kps: i64 = row.get(1)?;
                let cps: i64 = row.get(2)?;
                Ok((date, kps.max(0) as u64, cps.max(0) as u64))
            })
            .map_err(|e| format!("query summary range: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("read summary range: {e}"))?);
        }
        Ok(out)
    }

    fn upsert_daily_app_stats(
        &self,
        date_str: &str,
        app_stats: &HashMap<String, (u64, u64)>,
    ) -> Result<(), String> {
        let app_table = self.app_stats_table();
        if app_stats.is_empty() {
            let delete_sql = format!("DELETE FROM {} WHERE date = ?1", app_table);
            self.conn
                .execute(&delete_sql, [date_str])
                .map_err(|e| format!("delete empty app stats: {e}"))?;
            return Ok(());
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("begin app tx: {e}"))?;
        let delete_sql = format!("DELETE FROM {} WHERE date = ?1", app_table);
        tx.execute(&delete_sql, [date_str])
            .map_err(|e| format!("delete app stats: {e}"))?;
        let upsert_sql = format!(
            "INSERT OR REPLACE INTO {} (date, app, keys, clicks) VALUES (?1, ?2, ?3, ?4)",
            app_table
        );
        {
            let mut stmt = tx
                .prepare_cached(&upsert_sql)
                .map_err(|e| format!("prepare app upsert: {e}"))?;
            for (app, (keys, clicks)) in app_stats {
                stmt.execute([date_str, app, &keys.to_string(), &clicks.to_string()])
                    .map_err(|e| format!("upsert app stat: {e}"))?;
            }
        }
        tx.commit().map_err(|e| format!("commit app: {e}"))?;
        Ok(())
    }

    fn get_daily_app_stats_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, (u64, u64)>, String> {
        let app_table = self.app_stats_table();
        let sql = format!(
            "SELECT app, SUM(keys), SUM(clicks) FROM {} \
             WHERE date BETWEEN ?1 AND ?2 GROUP BY app",
            app_table
        );
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|e| format!("prepare app range: {e}"))?;
        let rows = stmt
            .query_map([start_date, end_date], |row| {
                let app: String = row.get(0)?;
                let keys: i64 = row.get(1)?;
                let clicks: i64 = row.get(2)?;
                Ok((app, keys.max(0) as u64, clicks.max(0) as u64))
            })
            .map_err(|e| format!("query app range: {e}"))?;
        let mut out = HashMap::new();
        for r in rows {
            let (app, keys, clicks) = r.map_err(|e| format!("read app range: {e}"))?;
            out.insert(app, (keys, clicks));
        }
        Ok(out)
    }

    fn export_to_json(
        &self,
        format: &str,
        start_date: Option<&str>,
        end_date: Option<&str>,
        progress: &ExportProgress,
    ) -> Result<String, String> {
        fn param(s: &str) -> Box<dyn rusqlite::types::ToSql> {
            Box::new(s.to_string())
        }
        let t = &self.table_name;
        let slots = self.slot_columns();
        let select_cols: Vec<String> = std::iter::once("date".to_string())
            .chain(slots.iter().map(|s| column_name(*s)))
            .collect();
        let (sql, count_sql, params): (String, String, Vec<Box<dyn rusqlite::types::ToSql>>) =
            match (start_date, end_date) {
                (Some(s), Some(e)) => (
                    format!(
                        "SELECT {} FROM {} WHERE date >= ?1 AND date <= ?2 ORDER BY date",
                        select_cols.join(", "),
                        t
                    ),
                    format!("SELECT COUNT(*) FROM {} WHERE date >= ?1 AND date <= ?2", t),
                    vec![param(s), param(e)],
                ),
                (Some(s), None) => (
                    format!(
                        "SELECT {} FROM {} WHERE date >= ?1 ORDER BY date",
                        select_cols.join(", "),
                        t
                    ),
                    format!("SELECT COUNT(*) FROM {} WHERE date >= ?1", t),
                    vec![param(s)],
                ),
                (None, Some(e)) => (
                    format!(
                        "SELECT {} FROM {} WHERE date <= ?1 ORDER BY date",
                        select_cols.join(", "),
                        t
                    ),
                    format!("SELECT COUNT(*) FROM {} WHERE date <= ?1", t),
                    vec![param(e)],
                ),
                (None, None) => (
                    format!("SELECT {} FROM {} ORDER BY date", select_cols.join(", "), t),
                    format!("SELECT COUNT(*) FROM {}", t),
                    vec![],
                ),
            };

        let params_refs: Vec<&dyn rusqlite::types::ToSql> =
            params.iter().map(|p| p.as_ref()).collect();

        let total: u64 = {
            let mut stmt = self
                .conn
                .prepare_cached(&count_sql)
                .map_err(|e| format!("prepare count: {e}"))?;
            let count: i64 = stmt
                .query_row(params_refs.as_slice(), |row| row.get::<_, i64>(0))
                .map_err(|e| format!("count: {e}"))?;
            count.max(0) as u64
        };
        progress.total.store(total, Ordering::Relaxed);

        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|e| format!("prepare export: {e}"))?;
        let mut rows = stmt
            .query(params_refs.as_slice())
            .map_err(|e| format!("query export: {e}"))?;

        let exported_at = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
        let mut out = String::with_capacity((total as usize).saturating_mul(80));

        out.push('{');
        write_json_str(&mut out, "backend");
        out.push_str(":\"sqlite\",");
        write_json_str(&mut out, "exported_at");
        out.push(':');
        write_json_str(&mut out, &exported_at);
        out.push_str(",\"records\":");

        let processed = match format {
            "flat" => {
                out.push('[');
                let mut first = true;
                let mut current = 0u64;
                let mut last_pct = -1i32;
                while let Some(row) = rows.next().map_err(|e| format!("row: {e}"))? {
                    current += 1;
                    let _pct = update_export_progress(progress, current, total, &mut last_pct);
                    let date: String = row
                        .get(0)
                        .map_err(|e| format!("get date: {e}"))?;
                    let mut pairs: Vec<(u32, i64)> = Vec::with_capacity(slots.len());
                    for (i, &slot) in slots.iter().enumerate() {
                        let v: Option<i64> = row
                            .get(i + 1)
                            .map_err(|e| format!("get col: {e}"))?;
                        if let Some(v) = v {
                            if v > 0 {
                                pairs.push((slot, v));
                            }
                        }
                    }
                    for (slot, v) in pairs {
                        if v <= 0 {
                            continue;
                        }
                        let Some(label) = slot_to_label(slot) else {
                            continue;
                        };
                        if first {
                            first = false;
                        } else {
                            out.push(',');
                        }
                        out.push_str("{\"date\":");
                        write_json_str(&mut out, &date);
                        out.push_str(",\"key\":");
                        write_json_str(&mut out, &label);
                        out.push_str(",\"count\":");
                        out.push_str(&v.to_string());
                        out.push('}');
                    }
                }
                out.push(']');
                current
            }
            _ => {
                out.push('{');
                let mut first_date = true;
                let mut current_date = String::new();
                let mut first_key = true;
                let mut current = 0u64;
                let mut last_pct = -1i32;
                while let Some(row) = rows.next().map_err(|e| format!("row: {e}"))? {
                    current += 1;
                    let _pct = update_export_progress(progress, current, total, &mut last_pct);
                    let date: String = row
                        .get(0)
                        .map_err(|e| format!("get date: {e}"))?;
                    let mut pairs: Vec<(u32, i64)> = Vec::with_capacity(slots.len());
                    for (i, &slot) in slots.iter().enumerate() {
                        let v: Option<i64> = row
                            .get(i + 1)
                            .map_err(|e| format!("get col: {e}"))?;
                        if let Some(v) = v {
                            if v > 0 {
                                pairs.push((slot, v));
                            }
                        }
                    }
                    if date != current_date {
                        if !first_date {
                            out.push('}');
                            out.push(',');
                        }
                        first_date = false;
                        current_date = date.clone();
                        first_key = true;
                        write_json_str(&mut out, &current_date);
                        out.push_str(":{");
                    }
                    for (slot, v) in pairs {
                        if v <= 0 {
                            continue;
                        }
                        let Some(label) = slot_to_label(slot) else {
                            continue;
                        };
                        if first_key {
                            first_key = false;
                        } else {
                            out.push(',');
                        }
                        write_json_str(&mut out, &label);
                        out.push(':');
                        out.push_str(&v.to_string());
                    }
                }
                if !first_date {
                    out.push('}');
                }
                out.push('}');
                current
            }
        };
        tdebug!(
            "sqlite",
            "export cursor exhausted: processed={}, expected={}",
            processed,
            total
        );
        out.push('}');
        Ok(out)
    }

    fn import_from_json(&mut self, json_str: &str, mode: ImportMode) -> Result<(), String> {
        let value: serde_json::Value =
            serde_json::from_str(json_str).map_err(|e| format!("parse json: {e}"))?;

        let records_map: HashMap<String, HashMap<String, u64>> = match value["records"] {
            serde_json::Value::Object(ref obj) => {
                let mut map = HashMap::new();
                for (date, data_value) in obj {
                    let data: HashMap<String, u64> =
                        serde_json::from_value(data_value.clone()).unwrap_or_default();
                    map.insert(date.clone(), data);
                }
                if map.is_empty() {
                    twarn!("sqlite", "Import JSON contains 0 records, skipping.");
                    return Ok(());
                }
                map
            }
            serde_json::Value::Array(ref arr) => {
                let mut map: HashMap<String, HashMap<String, u64>> = HashMap::new();
                for item in arr {
                    let date = item["date"].as_str().map(String::from);
                    let key = item["key"].as_str().map(String::from);
                    let count = item["count"].as_i64().and_then(validate_count).unwrap_or(0);
                    if let (Some(date), Some(key)) = (date, key) {
                        map.entry(date).or_default().insert(key, count);
                    }
                }
                if map.is_empty() {
                    twarn!("sqlite", "Import JSON contains 0 records, skipping.");
                    return Ok(());
                }
                map
            }
            _ => {
                return Err(
                    "Import JSON 'records' must be an object (nested) or array (flat)".to_string(),
                );
            }
        };

        for date in records_map.keys() {
            validate_date(date)?;
        }

        let total = records_map.len();
        let dates: Vec<&str> = records_map.keys().map(|s| s.as_str()).collect();

        // For Merge mode, read the existing wide rows first so we can add to them.
        let existing_map: HashMap<String, HashMap<String, u64>> = if mode == ImportMode::Merge {
            if dates.is_empty() {
                HashMap::new()
            } else {
                let mut map = HashMap::new();
                for date in &dates {
                    if let Ok(row) = self.read_wide_row(date) {
                        map.insert((*date).to_string(), row);
                    }
                }
                map
            }
        } else {
            HashMap::new()
        };

        // Resolve every slot we will ever need, then add the columns once
        // (outside the transaction, since ALTER TABLE inside a tx is fragile).
        let mut needed: Vec<u32> = Vec::new();
        for (_, incoming) in &records_map {
            for label in incoming.keys() {
                if let Some(s) = label_to_slot(label) {
                    needed.push(s);
                }
            }
        }
        if mode == ImportMode::Merge {
            for (_, existing) in &existing_map {
                for label in existing.keys() {
                    if let Some(s) = label_to_slot(label) {
                        needed.push(s);
                    }
                }
            }
        }
        self.ensure_columns(&needed);

        let delete_sql = format!("DELETE FROM {} WHERE date = ?1", self.table_name);
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("begin tx: {e}"))?;

        {
            let mut del_stmt = tx
                .prepare_cached(&delete_sql)
                .map_err(|e| format!("prepare delete: {e}"))?;
            for (date, incoming) in &records_map {
                del_stmt
                    .execute([date.as_str()])
                    .map_err(|e| format!("delete: {e}"))?;

                let data = if mode == ImportMode::Merge {
                    let mut merged = existing_map.get(date).cloned().unwrap_or_default();
                    for (k, v) in incoming {
                        *merged.entry(k.clone()).or_insert(0) += v;
                    }
                    merged
                } else {
                    incoming.clone()
                };

                let slot_vals = Self::map_to_slots(&data);
                if slot_vals.is_empty() {
                    continue;
                }
                let cols: Vec<String> = slot_vals.iter().map(|(s, _)| column_name(*s)).collect();
                let col_list = cols.join(", ");
                let placeholders: Vec<String> =
                    (0..slot_vals.len()).map(|i| format!("?{}", i + 2)).collect();
                let insert_sql = format!(
                    "INSERT INTO {} (date, {}) VALUES (?1, {})",
                    self.table_name,
                    col_list,
                    placeholders.join(", ")
                );
                let mut ins_stmt = tx
                    .prepare_cached(&insert_sql)
                    .map_err(|e| format!("prepare insert: {e}"))?;
                let mut params: Vec<Box<dyn rusqlite::types::ToSql>> =
                    Vec::with_capacity(slot_vals.len() + 1);
                params.push(Box::new(date.to_string()));
                for (_, count) in &slot_vals {
                    params.push(Box::new(*count as i64));
                }
                let params_refs: Vec<&dyn rusqlite::types::ToSql> =
                    params.iter().map(|p| p.as_ref()).collect();
                ins_stmt
                    .execute(params_refs.as_slice())
                    .map_err(|e| format!("insert: {e}"))?;
            }
        }

        tx.commit().map_err(|e| format!("commit: {e}"))?;

        tinfo!(
            "sqlite",
            "Imported {} date records from JSON (mode: {:?}).",
            total,
            mode
        );
        Ok(())
    }

    fn get_dates(&self) -> Result<Vec<String>, String> {
        let sql = format!("SELECT date FROM {} ORDER BY date", self.table_name);
        let mut stmt = self
            .conn
            .prepare_cached(&sql)
            .map_err(|e| format!("prepare dates: {e}"))?;
        let dates = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| format!("query dates: {e}"))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(dates)
    }

    fn clear_all(&self) -> Result<(), String> {
        let sql = format!("DELETE FROM {}", self.table_name);
        self.conn
            .execute(&sql, [])
            .map_err(|e| format!("clear fallback: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SqliteConfig;

    fn test_cfg(path: &str) -> SqliteConfig {
        SqliteConfig {
            path: path.to_string(),
            table: "daily_stats".to_string(),
            backup: None,
        }
    }

    #[test]
    fn wide_roundtrip() {
        let cfg = test_cfg(":memory:");
        let backend = SqliteBackend::new(&cfg);
        let mut data = HashMap::new();
        data.insert("a".to_string(), 10);
        data.insert("enter".to_string(), 5);
        data.insert("unknown_42".to_string(), 3);
        data.insert("m_unknown_7".to_string(), 2);
        backend.upsert_day_stats("2024-01-01", &data).unwrap();
        let got = backend.get_stats_for_day("2024-01-01").unwrap();
        assert_eq!(got.get("a"), Some(&10));
        assert_eq!(got.get("enter"), Some(&5));
        assert_eq!(got.get("unknown_42"), Some(&3));
        assert_eq!(got.get("m_unknown_7"), Some(&2));
    }

    #[test]
    fn unknown_keys_get_distinct_columns() {
        let cfg = test_cfg(":memory:");
        let backend = SqliteBackend::new(&cfg);
        let mut d1 = HashMap::new();
        d1.insert("unknown_42".to_string(), 1);
        d1.insert("unknown_99".to_string(), 2);
        backend.upsert_day_stats("2024-01-01", &d1).unwrap();
        let got = backend.get_stats_for_day("2024-01-01").unwrap();
        // Each unknown key keeps its own value (not merged into one bucket).
        assert_eq!(got.get("unknown_42"), Some(&1));
        assert_eq!(got.get("unknown_99"), Some(&2));
    }

    #[test]
    fn range_aggregation() {
        let cfg = test_cfg(":memory:");
        let backend = SqliteBackend::new(&cfg);
        let mut d1 = HashMap::new();
        d1.insert("a".to_string(), 10);
        let mut d2 = HashMap::new();
        d2.insert("a".to_string(), 5);
        d2.insert("b".to_string(), 2);
        backend.upsert_day_stats("2024-01-01", &d1).unwrap();
        backend.upsert_day_stats("2024-01-02", &d2).unwrap();
        let range = backend
            .get_stats_for_range("2024-01-01", "2024-01-02")
            .unwrap();
        assert_eq!(range.get("a"), Some(&15));
        assert_eq!(range.get("b"), Some(&2));
    }

    #[test]
    fn daily_totals() {
        let cfg = test_cfg(":memory:");
        let backend = SqliteBackend::new(&cfg);
        let mut d1 = HashMap::new();
        d1.insert("a".to_string(), 10);
        d1.insert("b".to_string(), 5);
        backend.upsert_day_stats("2024-01-01", &d1).unwrap();
        let totals = backend
            .get_daily_totals("2024-01-01", "2024-01-01")
            .unwrap();
        assert_eq!(totals, vec![("2024-01-01".to_string(), 15)]);
    }

    #[test]
    fn merge_adds_to_existing() {
        let cfg = test_cfg(":memory:");
        let backend = SqliteBackend::new(&cfg);
        let mut d1 = HashMap::new();
        d1.insert("a".to_string(), 10);
        backend.upsert_day_stats("2024-01-01", &d1).unwrap();
        let mut inc = HashMap::new();
        inc.insert("a".to_string(), 5);
        inc.insert("b".to_string(), 3);
        backend.merge_incremental_stats("2024-01-01", &inc).unwrap();
        let got = backend.get_stats_for_day("2024-01-01").unwrap();
        assert_eq!(got.get("a"), Some(&15));
        assert_eq!(got.get("b"), Some(&3));
    }

    #[test]
    fn migrate_long_to_wide() {
        let path = std::env::temp_dir().join(format!("km_migrate_test_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE daily_stats (date TEXT, key TEXT, count INTEGER, PRIMARY KEY (date, key))",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO daily_stats (date, key, count) VALUES (?1,?2,?3)",
                ["2024-01-01", "a", "10"],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO daily_stats (date, key, count) VALUES (?1,?2,?3)",
                ["2024-01-01", "b", "7"],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO daily_stats (date, key, count) VALUES (?1,?2,?3)",
                ["2024-01-02", "a", "3"],
            )
            .unwrap();
        }
        let cfg = test_cfg(path.to_str().unwrap());
        let backend = SqliteBackend::new(&cfg); // triggers migration
        let d1 = backend.get_stats_for_day("2024-01-01").unwrap();
        assert_eq!(d1.get("a"), Some(&10));
        assert_eq!(d1.get("b"), Some(&7));
        let d2 = backend.get_stats_for_day("2024-01-02").unwrap();
        assert_eq!(d2.get("a"), Some(&3));
        let _ = std::fs::remove_file(&path);
    }
}
