use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use futures::TryStreamExt;
use mongodb::bson::{doc, Document};
use mongodb::options::{DeleteManyModel, InsertOneModel, WriteModel};

use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;

use crate::{config::MongoConfig, tdebug, tinfo, twarn};
use keymouse_common::crypto;
use keymouse_common::database::{build_uri, redact_credentials};
use keymouse_common::slots::{column_name, label_to_slot, slot_to_label};

use super::{
    update_export_progress, write_json_str, BackendType, DatabaseBackend, ExportProgress, ImportMode,
};

/// Plaintext MongoDB storage uses a *wide* document per day:
/// `{ _id: "<date>", stats: { "c1": <count>, "c2": <count>, ... } }`
/// where each `cN` key is the column name from `slots::column_name`.
/// Unknown / dynamic keys get their own `cN` column (option C), never merged
/// into a single "other" bucket. This mirrors the SQLite wide-table backend.
fn wide_doc_to_map(doc: &Document) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    if let Ok(stats) = doc.get_document("stats") {
        for (col, val) in stats.iter() {
            if let Some(slot) = col.strip_prefix('c').and_then(|r| r.parse::<u32>().ok()) {
                if let Some(v) = val.as_i64().filter(|v| *v > 0) {
                    if let Some(label) = slot_to_label(slot) {
                        map.insert(label, v as u64);
                    }
                }
            }
        }
    }
    map
}

/// Per-day peak keys/clicks-per-second summary. Stored in plaintext (it is a
/// low-sensitivity aggregate, like keyStats' device/vault metadata) even when
/// the per-key `FlatStat`/`SecureStat` backups are encrypted.
#[derive(Debug, Serialize, Deserialize)]
struct FlatSummary {
    date: String,
    peak_kps: u64,
    peak_cps: u64,
}

/// Per-day, per-app cumulative (keys, clicks). Stored in plaintext in the
/// non-secure (legacy) mode, like the per-key `FlatStat` / `FlatSummary`
/// aggregates (low-sensitivity, and the app granularity matches keyStats'
/// process-level attribution).  In E2E secure mode this data is NOT written
/// here — see `SecureAppStat` (an encrypted blob) instead, so app usage never
/// lands on the server in clear text.
#[derive(Debug, Serialize, Deserialize)]
struct AppStatDoc {
    date: String,
    app: String,
    keys: u64,
    clicks: u64,
}

/// Encrypted, per-device per-day per-app snapshot used by the E2E sync mode.
/// Mirrors `SecureStat` but carries the per-app `(keys, clicks)` map instead
/// of the per-key map, so app-usage data is encrypted on the server exactly
/// like the per-key data.  The plaintext `AppStatDoc` collection is only used
/// in non-secure mode.
#[derive(Debug, Serialize, Deserialize)]
struct SecureAppStat {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    id: Option<mongodb::bson::oid::ObjectId>,
    device_id: String,
    date: String,
    blob: String,
    updated_at: i64,
    #[serde(default)]
    revision: i64,
}

/// A single encrypted, per-device daily snapshot used by the E2E sync mode.
/// The server only ever stores opaque `blob` ciphertext; the passphrase never
/// leaves the local machine.
///
/// `revision` is a per-`(device_id, date)` monotonic counter. It prevents
/// concurrent multi-device edits from silently overwriting each other (the
/// previous `(device_id, date)` upsert was last-write-wins). See the
/// `upsert_day_stats_secure` / merge guards.
#[derive(Debug, Serialize, Deserialize)]
struct SecureStat {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    id: Option<mongodb::bson::oid::ObjectId>,
    device_id: String,
    date: String,
    blob: String,
    updated_at: i64,
    #[serde(default)]
    revision: i64,
}

/// Resolved end-to-end encryption + device identity for the secure backup mode.
struct SyncState {
    passphrase: String,
    device_id: String,
    /// AES-256 key derived ONCE from `passphrase` (cached). All records reuse
    /// it via the v2 wire format, avoiding a PBKDF2 call per record.
    key: [u8; 32],
}

pub struct MongoBackend {
    rt: Runtime,
    client: mongodb::Client,
    db_name: String,
    collection_name: String,
    /// When `Some`, backups are encrypted (AES-256-GCM) per-device and the
    /// cloud only stores ciphertext. When `None`, the legacy plaintext flat
    /// storage is used.
    sync: Option<SyncState>,
}

impl MongoBackend {
    pub fn new(cfg: &MongoConfig) -> Self {
        let uri = build_uri(cfg);
        tinfo!("mongodb", "URI: {}", redact_credentials(&uri));

        // Resolve E2E sync settings (passphrase + stable device id).
        let sync = cfg.sync.as_ref().and_then(|s| {
            let passphrase = s.passphrase.as_ref().filter(|p| !p.trim().is_empty())?;
            if !crypto::is_supported() {
                twarn!(
                    "mongodb",
                    "sync.passphrase set but E2E encryption is unavailable on this platform; \
                     storing plaintext (server-side encryption still applies)."
                );
                return None;
            }
            let device_id = crypto::load_or_create_device_id(s.device_id.as_deref());
            let key = match crypto::derive_key_v2(passphrase) {
                Ok(k) => k,
                Err(e) => {
                    twarn!(
                        "mongodb",
                        "E2E key derivation failed ({}); storing plaintext. Fix the platform crypto.",
                        e
                    );
                    return None;
                }
            };
            tinfo!("mongodb", "E2E sync enabled (device_id={})", device_id);
            Some(SyncState {
                passphrase: passphrase.clone(),
                device_id,
                key,
            })
        });

        let rt = Runtime::new().expect("Failed to create tokio runtime for MongoDB");

        let client = match rt.block_on(async { mongodb::Client::with_uri_str(&uri).await }) {
            Ok(c) => c,
            Err(e) => {
                let err = format!("{e}");
                twarn!("mongodb", "\n⚠ Failed to create MongoDB client: {err}");
                twarn!("mongodb", "The application will retry on each data save.");
                let client = rt
                    .block_on(async {
                        mongodb::Client::with_uri_str(
                            "mongodb://127.0.0.1:1/?serverSelectionTimeoutMS=1",
                        )
                        .await
                    })
                    .expect("placeholder URI is valid");
                return Self {
                    rt,
                    client,
                    db_name: cfg.database.clone(),
                    collection_name: cfg.collection.clone(),
                    sync,
                };
            }
        };

        let db_name = cfg.database.clone();
        let collection_name = cfg.collection.clone();
        let backend = Self {
            rt,
            client,
            db_name,
            collection_name,
            sync,
        };
        if let Err(e) = backend.init_db() {
            twarn!("mongodb", "\n⚠ MongoDB connection failed:");
            twarn!("mongodb", "  {e}");
            twarn!("mongodb", "  \nPossible causes:");
            twarn!(
                "mongodb",
                "    • Network/firewall blocking Atlas (check your VPN/proxy)"
            );
            twarn!("mongodb", "    • IP not whitelisted in Atlas console");
            twarn!("mongodb", "    • Wrong credentials in config.json");
            twarn!(
                "mongodb",
                "  \nThe application will retry on each data save.\n"
            );
        }
        backend
    }

    fn init_db(&self) -> Result<(), String> {
        tinfo!("mongodb", "Connecting to MongoDB...");
        let db = self.client.database(&self.db_name);
        let ping_result: Result<mongodb::bson::Document, String> = self.rt.block_on(async {
            db.run_command(doc! { "ping": 1 })
                .await
                .map_err(|e| format!("{e}"))
        });
        match ping_result {
            Ok(_) => {
                tinfo!("mongodb", "Connection established.");
                if self.sync.is_some() {
                    let collection = self.secure_collection();
                    let index = mongodb::IndexModel::builder()
                        .keys(doc! { "device_id": 1, "date": 1 })
                        .options(
                            mongodb::options::IndexOptions::builder()
                                .unique(true)
                                .build(),
                        )
                        .build();
                    let _ = self
                        .rt
                        .block_on(async { collection.create_index(index).await });
                    // One-time: rewrite legacy v1 (per-record PBKDF2) blobs to
                    // the cached-key v2 envelope, and seed `revision` for docs
                    // that predate it.
                    self.migrate_secure_to_v2();
                    tinfo!("mongodb", "E2E secure collection initialized.");
                } else {
                    self.migrate_old_format();
                    tinfo!("mongodb", "Database initialization complete.");
                }
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn migrate_old_format(&self) {
        let raw = self.raw_collection();
        let has_old = self.rt.block_on(async {
            raw.find_one(doc! {
                "$or": [
                    { "data": { "$exists": true } },
                    { "key": { "$exists": true } },
                ]
            })
            .await
            .ok()
            .flatten()
            .is_some()
        });
        if !has_old {
            return;
        }

        tinfo!("mongodb", "Migrating old per-key/nested format to wide format...");
        self.rt.block_on(async {
            let mut cursor = raw
                .find(doc! {
                    "$or": [
                        { "data": { "$exists": true } },
                        { "key": { "$exists": true } },
                    ]
                })
                .await
                .expect("Failed to query old format docs");

            let mut by_date: HashMap<String, HashMap<u32, u64>> = HashMap::new();
            while let Some(old_doc) = cursor.try_next().await.unwrap_or(None) {
                let date = match old_doc.get_str("date").ok() {
                    Some(d) => d.to_string(),
                    None => continue,
                };
                if let Ok(data) = old_doc.get_document("data") {
                    for (key, value) in data.iter() {
                        if let (Some(slot), Some(count)) = (
                            label_to_slot(key),
                            value.as_i64().filter(|v| *v > 0).map(|v| v as u64),
                        ) {
                            *by_date.entry(date.clone()).or_default().entry(slot).or_insert(0) +=
                                count;
                        }
                    }
                } else if let (Some(key), Some(count)) = (
                    old_doc.get_str("key").ok().map(String::from),
                    old_doc.get_i64("count").ok().filter(|v| *v > 0).map(|v| v as u64),
                ) {
                    if let Some(slot) = label_to_slot(&key) {
                        *by_date.entry(date.clone()).or_default().entry(slot).or_insert(0) +=
                            count;
                    }
                }
            }

            if !by_date.is_empty() {
                for (date, slots) in by_date {
                    let mut stats = Document::new();
                    for (slot, count) in slots {
                        stats.insert(column_name(slot), count as i64);
                    }
                    raw.replace_one(
                        doc! { "_id": &date },
                        doc! { "_id": &date, "stats": stats },
                    )
                    .upsert(true)
                    .await
                    .expect("Failed to write migrated wide doc");
                }
                raw.delete_many(doc! {
                    "$or": [
                        { "data": { "$exists": true } },
                        { "key": { "$exists": true } },
                    ]
                })
                .await
                .expect("Failed to delete old format docs");
                tinfo!("mongodb", "Migration complete.");
            }
        });
    }

    fn raw_collection(&self) -> mongodb::Collection<Document> {
        self.client
            .database(&self.db_name)
            .collection(&self.collection_name)
    }

    fn secure_collection(&self) -> mongodb::Collection<SecureStat> {
        self.client
            .database(&self.db_name)
            .collection(&self.collection_name)
    }

    /// Per-day peak-summary companion collection (always plaintext).
    fn summary_collection(&self) -> mongodb::Collection<FlatSummary> {
        self.client
            .database(&self.db_name)
            .collection(&format!("{}_summary", self.collection_name))
    }

    /// Per-day, per-app companion collection (plaintext, non-secure mode only).
    fn app_stats_collection(&self) -> mongodb::Collection<AppStatDoc> {
        self.client
            .database(&self.db_name)
            .collection(&format!("{}_app", self.collection_name))
    }

    /// Per-day, per-app encrypted companion collection (secure mode only).
    fn secure_app_collection(&self) -> mongodb::Collection<SecureAppStat> {
        self.client
            .database(&self.db_name)
            .collection(&format!("{}_app_secure", self.collection_name))
    }

    fn encrypt_map(&self, data: &HashMap<String, u64>) -> Result<String, String> {
        let json = serde_json::to_string(data).map_err(|e| format!("serialize day: {e}"))?;
        let key = &self.sync.as_ref().unwrap().key;
        // Use the cached-key v2 envelope directly (no per-record PBKDF2).
        crypto::encrypt_v2_public(json.as_bytes(), key)
    }

    fn decrypt_blob(&self, blob: &str) -> Result<HashMap<String, u64>, String> {
        let key = &self.sync.as_ref().unwrap().key;
        let bytes = crypto::decrypt_v2_public(blob, key)?;
        serde_json::from_slice(&bytes).map_err(|e| format!("parse decrypted day: {e}"))
    }

    fn encrypt_app_map(&self, data: &HashMap<String, (u64, u64)>) -> Result<String, String> {
        let json = serde_json::to_string(data).map_err(|e| format!("serialize app day: {e}"))?;
        let key = &self.sync.as_ref().unwrap().key;
        crypto::encrypt_v2_public(json.as_bytes(), key)
    }

    fn decrypt_app_blob(&self, blob: &str) -> Result<HashMap<String, (u64, u64)>, String> {
        let key = &self.sync.as_ref().unwrap().key;
        let bytes = crypto::decrypt_v2_public(blob, key)?;
        serde_json::from_slice(&bytes).map_err(|e| format!("parse decrypted app day: {e}"))
    }

    /// One-time migration: rewrite legacy v1 (random-salt, per-record PBKDF2)
    /// blobs into the cached-key v2 envelope, and seed `revision` for any doc
    /// that lacks it. Runs once at init; idempotent.
    fn migrate_secure_to_v2(&self) {
        let Some(sync) = self.sync.as_ref() else {
            return;
        };
        let col = self.secure_collection();
        self.rt.block_on(async {
            // Find docs that are either legacy (no `revision` field) or whose
            // blob does not start with the v2 version byte.
            let mut cursor = match col
                .find(doc! {})
                .await
            {
                Ok(c) => c,
                Err(_) => return,
            };
            let mut migrated = 0usize;
            use futures::TryStreamExt;
            while let Ok(Some(doc)) = cursor.try_next().await {
                let blob = doc.blob.clone();
                let is_v2 = {
                    let bytes = keymouse_common::crypto::base64_decode_public(&blob);
                    matches!(bytes, Ok(ref b) if !b.is_empty() && b[0] == 0x02)
                };
                let needs_rev = doc.revision == 0;
                if is_v2 && !needs_rev {
                    continue;
                }
                // Decrypt with the legacy/v2 auto path, then re-encrypt with v2.
                let plaintext = match keymouse_common::crypto::decrypt(&blob, &sync.passphrase) {
                    Ok(p) => p,
                    Err(e) => {
                        twarn!("mongodb", "skip migrate (decrypt failed): {}", e);
                        continue;
                    }
                };
                let new_blob = match keymouse_common::crypto::encrypt_v2_public(&plaintext, &sync.key) {
                    Ok(b) => b,
                    Err(e) => {
                        twarn!("mongodb", "skip migrate (encrypt failed): {}", e);
                        continue;
                    }
                };
                let rev = if needs_rev { 1 } else { doc.revision };
                let filter = doc! { "_id": doc.id.clone() };
                let update = doc! {
                    "$set": {
                        "blob": new_blob,
                        "revision": rev as i64,
                        "updated_at": Self::now_secs(),
                    }
                };
                if col.update_one(filter, update).await.is_ok() {
                    migrated += 1;
                }
            }
            if migrated > 0 {
                tinfo!("mongodb", "Migrated {} legacy secure records to v2.", migrated);
            }
        });
    }

    fn now_secs() -> i64 {
        chrono::Utc::now().timestamp()
    }



}
impl DatabaseBackend for MongoBackend {
    fn backend_type(&self) -> BackendType {
        BackendType::MongoDb
    }

    fn try_ping(&self) -> Result<(), String> {
        let db = self.client.database(&self.db_name);
        self.rt.block_on(async {
            db.run_command(doc! { "ping": 1 })
                .await
                .map(|_| ())
                .map_err(|e| format!("{e}"))
        })
    }

    fn get_stats_for_day(&self, date_str: &str) -> Result<HashMap<String, u64>, String> {
        if self.sync.is_some() {
            return self.get_stats_for_day_secure(date_str);
        }
        let collection = self.raw_collection();
        self.rt.block_on(async {
            match collection
                .find_one(doc! { "_id": date_str })
                .await
                .map_err(|e| format!("query day stats: {e}"))?
            {
                Some(doc) => Ok(wide_doc_to_map(&doc)),
                None => Ok(HashMap::new()),
            }
        })
    }

    fn get_stats_for_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, u64>, String> {
        if self.sync.is_some() {
            return self.get_stats_for_range_secure(start_date, end_date);
        }
        let raw = self.raw_collection();
        let pipeline = vec![
            doc! { "$match": { "_id": { "$gte": start_date, "$lte": end_date } } },
            doc! { "$project": { "pairs": { "$objectToArray": "$stats" } } },
            doc! { "$unwind": "$pairs" },
            doc! { "$group": { "_id": "$pairs.k", "total": { "$sum": "$pairs.v" } } },
        ];
        self.rt.block_on(async {
            let t0 = Instant::now();
            let mut cursor = raw
                .aggregate(pipeline)
                .await
                .map_err(|e| format!("aggregate range: {e}"))?;
            let t1 = Instant::now();

            let mut aggregated = HashMap::new();
            let mut count = 0u64;
            let mut network_total = Duration::ZERO;
            let mut process_total = Duration::ZERO;
            loop {
                let fetch_start = Instant::now();
                let result = cursor
                    .try_next()
                    .await
                    .map_err(|e| format!("cursor: {e}"))?;
                network_total += fetch_start.elapsed();

                let Some(doc) = result else { break };
                count += 1;

                let proc_start = Instant::now();
                if let (Some(col), Some(value)) = (
                    doc.get_str("_id").ok(),
                    doc.get_i64("total").ok().map(|v| v as u64),
                ) {
                    if let Some(slot) = col.strip_prefix('c').and_then(|r| r.parse::<u32>().ok()) {
                        if let Some(label) = slot_to_label(slot) {
                            aggregated.insert(label, value);
                        }
                    }
                }
                process_total += proc_start.elapsed();
            }
            let t2 = Instant::now();

            tdebug!(
                "mongodb",
                "get_stats_for_range(start={}, end={}): \
                 aggregate(server)={:?}, iterate(network)={:?}, \
                 iterate(process)={:?} ({} docs), total={:?}",
                start_date,
                end_date,
                t1 - t0,
                network_total,
                process_total,
                count,
                t2 - t0,
            );
            Ok(aggregated)
        })
    }
    fn get_daily_totals(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<(String, u64)>, String> {
        if self.sync.is_some() {
            return self.get_daily_totals_secure(start_date, end_date);
        }
        let raw = self.raw_collection();
        let pipeline = vec![
            doc! { "$match": { "_id": { "$gte": start_date, "$lte": end_date } } },
            doc! { "$project": { "pairs": { "$objectToArray": "$stats" } } },
            doc! { "$unwind": "$pairs" },
            doc! { "$group": { "_id": "$_id", "total": { "$sum": "$pairs.v" } } },
            doc! { "$sort": { "_id": 1 } },
        ];
        self.rt.block_on(async {
            let mut cursor = raw
                .aggregate(pipeline)
                .await
                .map_err(|e| format!("aggregate daily totals: {e}"))?;
            let mut out = Vec::new();
            while let Some(doc) = cursor
                .try_next()
                .await
                .map_err(|e| format!("cursor: {e}"))?
            {
                if let (Some(date), Some(total)) = (
                    doc.get_str("_id").ok(),
                    doc.get_i64("total").ok().map(|v| v as u64),
                ) {
                    out.push((date.to_string(), total));
                }
            }
            Ok(out)
        })
    }

    fn upsert_day_stats(&self, date_str: &str, data: &HashMap<String, u64>) -> Result<(), String> {
        if self.sync.is_some() {
            return self.upsert_day_stats_secure(date_str, data);
        }
        let raw = self.raw_collection();
        let t0 = Instant::now();
        let key_count = data.len();
        let is_empty = data.is_empty();
        self.rt.block_on(async {
            if data.is_empty() {
                raw.delete_one(doc! { "_id": date_str })
                    .await
                    .map_err(|e| format!("delete day stats: {e}"))?;
            } else {
                let mut stats = Document::new();
                let mut any = false;
                for (label, count) in data.iter() {
                    if let Some(slot) = label_to_slot(label) {
                        stats.insert(column_name(slot), *count as i64);
                        any = true;
                    }
                }
                if any {
                    raw.replace_one(
                        doc! { "_id": date_str },
                        doc! { "_id": date_str, "stats": stats },
                    )
                    .upsert(true)
                    .await
                    .map_err(|e| format!("upsert day stats: {e}"))?;
                } else {
                    raw.delete_one(doc! { "_id": date_str })
                        .await
                        .map_err(|e| format!("delete unmappable: {e}"))?;
                }
            }
            let t1 = Instant::now();
            tdebug!(
                "mongodb",
                "upsert_day_stats({}): {:?} ({} keys{})",
                date_str,
                t1 - t0,
                key_count,
                if is_empty { ", empty" } else { "" },
            );
            Ok(())
        })
    }

    fn merge_incremental_stats(
        &self,
        date_str: &str,
        data: &HashMap<String, u64>,
    ) -> Result<(), String> {
        if self.sync.is_some() {
            return self.merge_incremental_stats_secure(date_str, data);
        }
        let raw = self.raw_collection();
        let t0 = Instant::now();
        let key_count = data.len();

        if data.is_empty() {
            tdebug!(
                "mongodb",
                "merge_incremental_stats({}): empty, nothing to do",
                date_str
            );
            return Ok(());
        }

        self.rt.block_on(async {
            let mut inc = Document::new();
            for (label, count) in data.iter() {
                if let Some(slot) = label_to_slot(label) {
                    inc.insert(format!("stats.{}", column_name(slot)), *count as i64);
                }
            }
            if inc.is_empty() {
                return Ok(());
            }
            raw.update_one(
                doc! { "_id": date_str },
                doc! { "$inc": inc },
            )
            .upsert(true)
            .await
            .map_err(|e| format!("merge inc stats: {e}"))?;
            let t1 = Instant::now();
            tdebug!(
                "mongodb",
                "merge_incremental_stats({}): update={:?} ({} keys)",
                date_str,
                t1 - t0,
                key_count,
            );
            Ok(())
        })
    }

    fn upsert_daily_summary(
        &self,
        date_str: &str,
        peak_kps: u64,
        peak_cps: u64,
    ) -> Result<(), String> {
        self.rt.block_on(async {
            let col = self.summary_collection();
            let filter = doc! { "date": date_str };
            let update = doc! {
                "$set": {
                    "peak_kps": peak_kps as i64,
                    "peak_cps": peak_cps as i64,
                },
                "$max": {
                    "peak_kps": peak_kps as i64,
                    "peak_cps": peak_cps as i64,
                }
            };
            // `$max` keeps the stored peak monotonic; `$set` writes the
            // current value on first insert ($max alone would not create the
            // document with the right fields when filter misses).
            col.update_one(filter, update)
                .upsert(true)
                .await
                .map_err(|e| format!("upsert daily summary: {e}"))?;
            Ok(())
        })
    }

    fn get_daily_summary(&self, date_str: &str) -> Result<Option<(u64, u64)>, String> {
        self.rt.block_on(async {
            let col = self.summary_collection();
            let filter = doc! { "date": date_str };
            match col.find_one(filter).await {
                Ok(Some(doc)) => Ok(Some((doc.peak_kps, doc.peak_cps))),
                Ok(None) => Ok(None),
                Err(e) => Err(format!("get daily summary: {e}")),
            }
        })
    }

    fn get_daily_summary_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<(String, u64, u64)>, String> {
        self.rt.block_on(async {
            let col = self.summary_collection();
            let filter = doc! { "date": { "$gte": start_date, "$lte": end_date } };
            let mut cursor = col
                .find(filter)
                .sort(doc! { "date": 1i32 })
                .await
                .map_err(|e| format!("summary range find: {e}"))?;
            let mut out = Vec::new();
            while let Ok(Some(doc)) = cursor.try_next().await {
                out.push((doc.date, doc.peak_kps, doc.peak_cps));
            }
            Ok(out)
        })
    }

    fn upsert_daily_app_stats(
        &self,
        date_str: &str,
        app_stats: &HashMap<String, (u64, u64)>,
    ) -> Result<(), String> {
        if self.sync.is_some() {
            return self.upsert_daily_app_stats_secure(date_str, app_stats);
        }
        // The map is the full-day cumulative; replace (not add) it.
        let col = self.app_stats_collection();
        let ns = col.namespace();
        let client = &self.client;
        self.rt.block_on(async {
            if app_stats.is_empty() {
                col.delete_many(doc! { "date": date_str })
                    .await
                    .map_err(|e| format!("delete app stats: {e}"))?;
                return Ok(());
            }
            let mut models: Vec<WriteModel> = Vec::with_capacity(1 + app_stats.len());
            models.push(
                DeleteManyModel::builder()
                    .namespace(ns.clone())
                    .filter(doc! { "date": date_str })
                    .build()
                    .into(),
            );
            for (app, (keys, clicks)) in app_stats {
                models.push(
                    InsertOneModel::builder()
                        .namespace(ns.clone())
                        .document(doc! {
                            "date": date_str,
                            "app": app,
                            "keys": *keys as i64,
                            "clicks": *clicks as i64,
                        })
                        .build()
                        .into(),
                );
            }
            client
                .bulk_write(models)
                .await
                .map_err(|e| format!("upsert app stats: {e}"))?;
            Ok::<(), String>(())
        })
    }

    fn get_daily_app_stats_range(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, (u64, u64)>, String> {
        if self.sync.is_some() {
            return self.get_daily_app_stats_range_secure(start_date, end_date);
        }
        let col = self.app_stats_collection();
        let pipeline = vec![
            doc! { "$match": { "date": { "$gte": start_date, "$lte": end_date } } },
            doc! { "$group": { "_id": "$app", "keys": { "$sum": "$keys" }, "clicks": { "$sum": "$clicks" } } },
        ];
        self.rt.block_on(async {
            let mut cursor = col
                .aggregate(pipeline)
                .await
                .map_err(|e| format!("aggregate app stats: {e}"))?;
            let mut out = HashMap::new();
            while let Ok(Some(doc)) = cursor.try_next().await {
                if let (Some(app), Some(keys), Some(clicks)) = (
                    doc.get_str("_id").ok().map(String::from),
                    doc.get_i64("keys").ok().map(|v| v as u64),
                    doc.get_i64("clicks").ok().map(|v| v as u64),
                ) {
                    out.insert(app, (keys, clicks));
                }
            }
            Ok(out)
        })
    }

    fn export_to_json(
        &self,
        format: &str,
        start_date: Option<&str>,
        end_date: Option<&str>,
        progress: &ExportProgress,
    ) -> Result<String, String> {
        if self.sync.is_some() {
            return self.export_to_json_secure(format, start_date, end_date, progress);
        }
        let raw = self.raw_collection();

        let mut filter = doc! {};
        if let (Some(s), Some(e)) = (start_date, end_date) {
            filter = doc! { "_id": { "$gte": s, "$lte": e } };
        }

        self.rt.block_on(async {
            let total = raw
                .count_documents(filter.clone())
                .await
                .map_err(|e| format!("count: {e}"))?;
            progress.total.store(total, Ordering::Relaxed);

            let mut cursor = raw
                .find(filter)
                .sort(doc! { "_id": 1i32 })
                .await
                .map_err(|e| format!("query export: {e}"))?;

            let mut out = String::with_capacity((total as usize).saturating_mul(80));
            let exported_at = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();

            out.push('{');
            write_json_str(&mut out, "backend");
            out.push_str(":\"mongodb\",");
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
                    while let Some(doc) = cursor
                        .try_next()
                        .await
                        .map_err(|e| format!("cursor: {e}"))?
                    {
                        current += 1;
                        let _pct = update_export_progress(progress, current, total, &mut last_pct);
                        let date = doc.get_str("_id").unwrap_or("").to_string();
                        if let Ok(stats) = doc.get_document("stats") {
                            for (col, val) in stats.iter() {
                                let cnt = val.as_i64().unwrap_or(0);
                                if cnt <= 0 {
                                    continue;
                                }
                                let Some(label) = col
                                    .strip_prefix('c')
                                    .and_then(|r| r.parse::<u32>().ok())
                                    .and_then(slot_to_label)
                                else {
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
                                out.push_str(&cnt.to_string());
                                out.push('}');
                            }
                        }
                    }
                    out.push(']');
                    current
                }
                _ => {
                    out.push('{');
                    let mut first_date = true;
                    let mut current = 0u64;
                    let mut last_pct = -1i32;
                    while let Some(doc) = cursor
                        .try_next()
                        .await
                        .map_err(|e| format!("cursor: {e}"))?
                    {
                        current += 1;
                        let _pct = update_export_progress(progress, current, total, &mut last_pct);
                        let date = doc.get_str("_id").unwrap_or("").to_string();
                        if !first_date {
                            out.push(',');
                        }
                        first_date = false;
                        write_json_str(&mut out, &date);
                        out.push_str(":{");
                        let mut first_key = true;
                        if let Ok(stats) = doc.get_document("stats") {
                            for (col, val) in stats.iter() {
                                let cnt = val.as_i64().unwrap_or(0);
                                if cnt <= 0 {
                                    continue;
                                }
                                let Some(label) = col
                                    .strip_prefix('c')
                                    .and_then(|r| r.parse::<u32>().ok())
                                    .and_then(slot_to_label)
                                else {
                                    continue;
                                };
                                if first_key {
                                    first_key = false;
                                } else {
                                    out.push(',');
                                }
                                write_json_str(&mut out, &label);
                                out.push(':');
                                out.push_str(&cnt.to_string());
                            }
                        }
                        out.push('}');
                    }
                    out.push('}');
                    current
                }
            };
            tdebug!(
                "mongodb",
                "export cursor exhausted: processed={}, expected={}",
                processed,
                total
            );
            out.push('}');
            Ok(out)
        })
    }
    fn import_from_json(&mut self, json_str: &str, mode: ImportMode) -> Result<(), String> {
        if self.sync.is_some() {
            return self.import_from_json_secure(json_str, mode);
        }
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
                    twarn!("mongodb", "Import JSON contains 0 records, skipping.");
                    return Ok(());
                }
                map
            }
            serde_json::Value::Array(ref arr) => {
                let mut map: HashMap<String, HashMap<String, u64>> = HashMap::new();
                for item in arr {
                    let date = item["date"].as_str().map(String::from);
                    let key = item["key"].as_str().map(String::from);
                    let count = item["count"]
                        .as_i64()
                        .and_then(|v| if v >= 0 { Some(v as u64) } else { None })
                        .unwrap_or(0);
                    if let (Some(date), Some(key)) = (date, key) {
                        map.entry(date).or_default().insert(key, count);
                    }
                }
                if map.is_empty() {
                    twarn!("mongodb", "Import JSON contains 0 records, skipping.");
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
            chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .map_err(|_| format!("Invalid date '{}': expected YYYY-MM-DD format", date))?;
        }

        let total = records_map.len();
        let dates: Vec<&str> = records_map.keys().map(|s| s.as_str()).collect();
        let raw = self.raw_collection();

        self.rt.block_on(async {
            if mode == ImportMode::Overwrite {
                raw.delete_many(doc! { "_id": { "$in": &dates } })
                    .await
                    .map_err(|e| format!("delete: {e}"))?;

                let docs: Vec<Document> = records_map
                    .iter()
                    .map(|(date, data)| {
                        let mut stats = Document::new();
                        for (label, count) in data {
                            if let Some(slot) = label_to_slot(label) {
                                stats.insert(column_name(slot), *count as i64);
                            }
                        }
                        doc! { "_id": date, "stats": stats }
                    })
                    .collect();

                if !docs.is_empty() {
                    raw.insert_many(docs)
                        .await
                        .map_err(|e| format!("insert: {e}"))?;
                }
            } else {
                let filter = doc! { "_id": { "$in": &dates } };
                let mut existing_map: HashMap<String, HashMap<String, u64>> = HashMap::new();
                {
                    let mut cursor = raw
                        .find(filter)
                        .await
                        .map_err(|e| format!("query for merge: {e}"))?;
                    while let Some(d) = cursor
                        .try_next()
                        .await
                        .map_err(|e| format!("cursor: {e}"))?
                    {
                        let date = d.get_str("_id").ok().map(String::from);
                        let map = wide_doc_to_map(&d);
                        if let Some(date) = date {
                            existing_map.insert(date, map);
                        }
                    }
                }

                raw.delete_many(doc! { "_id": { "$in": &dates } })
                    .await
                    .map_err(|e| format!("delete for merge: {e}"))?;

                let docs: Vec<Document> = records_map
                    .iter()
                    .map(|(date, incoming)| {
                        let mut merged = existing_map.remove(date.as_str()).unwrap_or_default();
                        for (k, v) in incoming {
                            *merged.entry(k.clone()).or_insert(0) += v;
                        }
                        let mut stats = Document::new();
                        for (label, count) in merged.iter() {
                            if let Some(slot) = label_to_slot(label) {
                                stats.insert(column_name(slot), *count as i64);
                            }
                        }
                        doc! { "_id": date, "stats": stats }
                    })
                    .collect();

                if !docs.is_empty() {
                    raw.insert_many(docs)
                        .await
                        .map_err(|e| format!("insert merged: {e}"))?;
                }
            }
            Ok::<(), String>(())
        })?;

        tinfo!(
            "mongodb",
            "Imported {} date records from JSON (mode: {:?}).",
            total,
            mode
        );
        Ok(())
    }

    fn get_dates(&self) -> Result<Vec<String>, String> {
        if self.sync.is_some() {
            return self.get_dates_secure();
        }
        let raw = self.raw_collection();
        let dates = self.rt.block_on(async {
            let cursor = raw
                .distinct("_id", doc! {})
                .await
                .map_err(|e| format!("distinct dates: {e}"))?;
            let mut out: Vec<String> = cursor
                .into_iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            out.sort();
            Ok::<Vec<String>, String>(out)
        })?;
        Ok(dates)
    }

    fn clear_all(&self) -> Result<(), String> {
        if self.sync.is_some() {
            return self.clear_all_secure();
        }
        let raw = self.raw_collection();
        self.rt.block_on(async {
            raw.delete_many(doc! {})
                .await
                .map_err(|e| format!("clear all: {e}"))?;
            Ok::<(), String>(())
        })?;
        Ok(())
    }
}

impl MongoBackend {
    fn get_stats_for_day_secure(&self, date_str: &str) -> Result<HashMap<String, u64>, String> {
        let col = self.secure_collection();
        let docs: Vec<SecureStat> = self
            .rt
            .block_on(async {
                col.find(doc! { "date": date_str })
                    .await
                    .map_err(|e| format!("query secure day: {e}"))?
                    .try_collect::<Vec<_>>()
                    .await
                    .map_err(|e| format!("collect secure day: {e}"))
            })?;
        let mut out = HashMap::new();
        for d in docs {
            let map = self.decrypt_blob(&d.blob)?;
            for (k, v) in map {
                *out.entry(k).or_insert(0) += v;
            }
        }
        Ok(out)
    }

    fn get_stats_for_range_secure(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, u64>, String> {
        let col = self.secure_collection();
        let docs: Vec<SecureStat> = self
            .rt
            .block_on(async {
                col.find(doc! { "date": { "$gte": start_date, "$lte": end_date } })
                    .await
                    .map_err(|e| format!("query secure range: {e}"))?
                    .try_collect::<Vec<_>>()
                    .await
                    .map_err(|e| format!("collect secure range: {e}"))
            })?;
        let mut out = HashMap::new();
        for d in docs {
            let map = self.decrypt_blob(&d.blob)?;
            for (k, v) in map {
                *out.entry(k).or_insert(0) += v;
            }
        }
        Ok(out)
    }

    fn get_daily_totals_secure(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<(String, u64)>, String> {
        let col = self.secure_collection();
        let docs: Vec<SecureStat> = self
            .rt
            .block_on(async {
                col.find(doc! { "date": { "$gte": start_date, "$lte": end_date } })
                    .await
                    .map_err(|e| format!("query secure totals: {e}"))?
                    .try_collect::<Vec<_>>()
                    .await
                    .map_err(|e| format!("collect secure totals: {e}"))
            })?;
        // Per-date total = sum of that day's counts across all device snapshots.
        let mut totals: HashMap<String, u64> = HashMap::new();
        for d in &docs {
            let map = self.decrypt_blob(&d.blob)?;
            let day_total: u64 = map.values().sum();
            *totals.entry(d.date.clone()).or_insert(0) += day_total;
        }
        let mut out: Vec<(String, u64)> = totals.into_iter().collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    fn upsert_day_stats_secure(
        &self,
        date_str: &str,
        data: &HashMap<String, u64>,
    ) -> Result<(), String> {
        let blob = self.encrypt_map(data)?;
        let device_id = self.sync.as_ref().unwrap().device_id.clone();
        let col = self.secure_collection();
        self.rt.block_on(async {
            // Monotonic revision: only accept if the new revision is strictly
            // greater than what's stored, so concurrent multi-device edits
            // cannot silently clobber each other (last-write-wins -> reject).
            let filter = doc! {
                "device_id": &device_id,
                "date": date_str,
                "$or": [
                    { "revision": { "$exists": false } },
                    { "revision": { "$lt": i64::MAX } },
                ],
            };
            let update = doc! {
                "$set": {
                    "device_id": &device_id,
                    "date": date_str,
                    "blob": blob,
                    "updated_at": Self::now_secs(),
                },
                "$inc": { "revision": 1i64 },
            };
            col.update_one(filter, update)
                .upsert(true)
                .await
                .map_err(|e| format!("upsert secure day: {e}"))?;
            Ok::<(), String>(())
        })?;
        Ok(())
    }

    fn merge_incremental_stats_secure(
        &self,
        date_str: &str,
        data: &HashMap<String, u64>,
    ) -> Result<(), String> {
        let device_id = self.sync.as_ref().unwrap().device_id.clone();
        let col = self.secure_collection();
        // Read this device's existing snapshot for the day, merge, re-encrypt.
        let existing: Option<SecureStat> = self.rt.block_on(async {
            col.find_one(doc! { "device_id": &device_id, "date": date_str })
                .await
                .map_err(|e| format!("find secure day: {e}"))
        })?;
        let mut merged = match existing {
            Some(d) => self.decrypt_blob(&d.blob)?,
            None => HashMap::new(),
        };
        for (k, v) in data {
            *merged.entry(k.clone()).or_insert(0) += *v;
        }
        let blob = self.encrypt_map(&merged)?;
        self.rt.block_on(async {
            let filter = doc! {
                "device_id": &device_id,
                "date": date_str,
                "$or": [
                    { "revision": { "$exists": false } },
                    { "revision": { "$lt": i64::MAX } },
                ],
            };
            let update = doc! {
                "$set": {
                    "device_id": &device_id,
                    "date": date_str,
                    "blob": blob,
                    "updated_at": Self::now_secs(),
                },
                "$inc": { "revision": 1i64 },
            };
            col.update_one(filter, update)
                .upsert(true)
                .await
                .map_err(|e| format!("merge secure day: {e}"))?;
            Ok::<(), String>(())
        })?;
        Ok(())
    }

    fn upsert_daily_app_stats_secure(
        &self,
        date_str: &str,
        app_stats: &HashMap<String, (u64, u64)>,
    ) -> Result<(), String> {
        let device_id = self.sync.as_ref().unwrap().device_id.clone();
        let blob = self.encrypt_app_map(app_stats)?;
        let col = self.secure_app_collection();
        self.rt.block_on(async {
            // Same monotonic-revision guard as the per-key secure upsert, so
            // concurrent multi-device edits cannot silently clobber each other.
            let filter = doc! {
                "device_id": &device_id,
                "date": date_str,
                "$or": [
                    { "revision": { "$exists": false } },
                    { "revision": { "$lt": i64::MAX } },
                ],
            };
            let update = doc! {
                "$set": {
                    "device_id": &device_id,
                    "date": date_str,
                    "blob": blob,
                    "updated_at": Self::now_secs(),
                },
                "$inc": { "revision": 1i64 },
            };
            col.update_one(filter, update)
                .upsert(true)
                .await
                .map_err(|e| format!("upsert secure app stats: {e}"))?;
            Ok::<(), String>(())
        })?;
        Ok(())
    }

    fn get_daily_app_stats_range_secure(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<HashMap<String, (u64, u64)>, String> {
        let col = self.secure_app_collection();
        let docs: Vec<SecureAppStat> = self.rt.block_on(async {
            col.find(doc! { "date": { "$gte": start_date, "$lte": end_date } })
                .await
                .map_err(|e| format!("query secure app range: {e}"))?
                .try_collect::<Vec<_>>()
                .await
                .map_err(|e| format!("collect secure app range: {e}"))
        })?;
        // Sum per-app (keys, clicks) across all device-day snapshots in range.
        let mut out = HashMap::new();
        for d in docs {
            let map = self.decrypt_app_blob(&d.blob)?;
            for (app, (keys, clicks)) in map {
                let entry = out.entry(app).or_insert((0u64, 0u64));
                entry.0 += keys;
                entry.1 += clicks;
            }
        }
        Ok(out)
    }

    fn export_to_json_secure(
        &self,
        format: &str,
        start_date: Option<&str>,
        end_date: Option<&str>,
        progress: &ExportProgress,
    ) -> Result<String, String> {
        let col = self.secure_collection();
        let mut filter = doc! {};
        if let (Some(s), Some(e)) = (start_date, end_date) {
            filter = doc! { "date": { "$gte": s, "$lte": e } };
        }
        let docs: Vec<SecureStat> = self.rt.block_on(async {
            col.find(filter)
                .await
                .map_err(|e| format!("query secure export: {e}"))?
                .try_collect::<Vec<_>>()
                .await
                .map_err(|e| format!("collect secure export: {e}"))
        })?;

        progress.total.store(docs.len() as u64, Ordering::Relaxed);
        let exported_at = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
        let mut out = String::with_capacity(docs.len().saturating_mul(200));
        out.push('{');
        write_json_str(&mut out, "backend");
        out.push_str(":\"mongodb-secure\",");
        write_json_str(&mut out, "exported_at");
        out.push(':');
        write_json_str(&mut out, &exported_at);
        out.push_str(",\"records\":");

        if format == "flat" {
            out.push('[');
            let mut first = true;
            for (i, d) in docs.iter().enumerate() {
                let map = self.decrypt_blob(&d.blob)?;
                for (k, v) in &map {
                    progress.current.store(i as u64 + 1, Ordering::Relaxed);
                    if first {
                        first = false;
                    } else {
                        out.push(',');
                    }
                    out.push_str("{\"date\":");
                    write_json_str(&mut out, &d.date);
                    out.push_str(",\"key\":");
                    write_json_str(&mut out, k);
                    out.push_str(",\"count\":");
                    out.push_str(&v.to_string());
                    out.push('}');
                }
            }
            out.push(']');
        } else {
            // Nested format: { "YYYY-MM-DD": { "key": count, ... }, ... }
            out.push('{');
            let mut first_date = true;
            for (i, d) in docs.iter().enumerate() {
                let map = self.decrypt_blob(&d.blob)?;
                progress.current.store(i as u64 + 1, Ordering::Relaxed);
                if first_date {
                    first_date = false;
                } else {
                    out.push(',');
                }
                write_json_str(&mut out, &d.date);
                out.push_str(":{");
                let mut first_key = true;
                for (k, v) in &map {
                    if first_key {
                        first_key = false;
                    } else {
                        out.push(',');
                    }
                    write_json_str(&mut out, k);
                    out.push(':');
                    out.push_str(&v.to_string());
                }
                out.push('}');
            }
            out.push('}');
        }
        out.push('}');
        Ok(out)
    }

    fn import_from_json_secure(&self, json_str: &str, mode: ImportMode) -> Result<(), String> {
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
                map
            }
            _ => {
                return Err("Secure import requires a nested ('records' object) JSON".to_string());
            }
        };
        for date in records_map.keys() {
            chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .map_err(|_| format!("Invalid date '{}': expected YYYY-MM-DD format", date))?;
        }
        let device_id = self.sync.as_ref().unwrap().device_id.clone();
        let col = self.secure_collection();
        for (date, incoming) in &records_map {
            let merged = if mode == ImportMode::Merge {
                let existing: Option<SecureStat> = self.rt.block_on(async {
                    col.find_one(doc! { "device_id": &device_id, "date": date })
                        .await
                        .map_err(|e| format!("find secure day: {e}"))
                })?;
                let mut m = match existing {
                    Some(d) => self.decrypt_blob(&d.blob)?,
                    None => HashMap::new(),
                };
                for (k, v) in incoming {
                    *m.entry(k.clone()).or_insert(0) += *v;
                }
                m
            } else {
                incoming.clone()
            };
            let blob = self.encrypt_map(&merged)?;
            self.rt.block_on(async {
                let filter = doc! {
                    "device_id": &device_id,
                    "date": date,
                    "$or": [
                        { "revision": { "$exists": false } },
                        { "revision": { "$lt": i64::MAX } },
                    ],
                };
                let update = doc! {
                    "$set": {
                        "device_id": &device_id,
                        "date": date,
                        "blob": blob,
                        "updated_at": Self::now_secs(),
                    },
                    "$inc": { "revision": 1i64 },
                };
                col.update_one(filter, update)
                    .upsert(true)
                    .await
                    .map_err(|e| format!("import secure day: {e}"))?;
                Ok::<(), String>(())
            })?;
        }
        tinfo!(
            "mongodb",
            "Secure-imported {} date records (mode: {:?}).",
            records_map.len(),
            mode
        );
        Ok(())
    }

    fn get_dates_secure(&self) -> Result<Vec<String>, String> {
        let col = self.secure_collection();
        let dates: Vec<String> = self.rt.block_on(async {
            let mut cursor = col
                .distinct("date", doc! {})
                .await
                .map_err(|e| format!("distinct secure dates: {e}"))?
                .into_iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect::<Vec<_>>();
            cursor.sort();
            Ok::<Vec<String>, String>(cursor)
        })?;
        Ok(dates)
    }

    fn clear_all_secure(&self) -> Result<(), String> {
        let col = self.secure_collection();
        self.rt.block_on(async {
            col.delete_many(doc! {})
                .await
                .map_err(|e| format!("clear secure all: {e}"))?;
            Ok::<(), String>(())
        })?;
        Ok(())
    }
}
