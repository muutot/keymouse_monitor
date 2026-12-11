import io

p = "src/database/mongodb.rs"
with open(p, "rb") as f:
    raw = f.read()
text = raw.replace(b"\r\n", b"\n").decode("utf-8")


def replace_span(text, start, end, new):
    i = text.find(start)
    assert i != -1, f"START not found: {start[:50]!r}"
    j = text.find(end, i + len(start))
    assert j != -1, f"END not found: {end[:50]!r}"
    return text[:i] + new + text[j:]


repls = []

# R1 imports
repls.append(("R1",
'''use flowdesk_common::database::{build_uri, redact_credentials};
use flowdesk_common::crypto;

use super::{''',
'''use flowdesk_common::crypto;
use flowdesk_common::database::{build_uri, redact_credentials};
use flowdesk_common::slots::{column_name, label_to_slot, slot_to_label};

use mongodb::options::{ReplaceOptions, UpdateOptions};

use super::{'''))

# R2 FlatStat -> comment + helper
repls.append(("R2",
'''#[derive(Debug, Serialize, Deserialize)]
struct FlatStat {
    date: String,
    key: String,
    count: u64,
}''',
'''/// Plaintext MongoDB storage uses a *wide* document per day:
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
}'''))

# R3 remove flat_collection
repls.append(("R3",
'''    fn flat_collection(&self) -> mongodb::Collection<FlatStat> {
        self.client
            .database(&self.db_name)
            .collection(&self.collection_name)
    }

    fn secure_collection(&self) -> mongodb::Collection<SecureStat> {''',
'''    fn secure_collection(&self) -> mongodb::Collection<SecureStat> {'''))

# R4 init_db else-branch drop old index
repls.append(("R4",
'''                } else {
                    let collection = self.raw_collection();
                    let index = mongodb::IndexModel::builder()
                        .keys(doc! { "date": 1, "key": 1 })
                        .build();
                    let _ = self
                        .rt
                        .block_on(async { collection.create_index(index).await });
                    self.migrate_old_format();
                    tinfo!("mongodb", "Database initialization complete.");
                }''',
'''                } else {
                    self.migrate_old_format();
                    tinfo!("mongodb", "Database initialization complete.");
                }'''))

# R5 migrate_old_format
repls.append(("R5",
'''    fn migrate_old_format(&self) {
        let raw = self.raw_collection();
        let has_old = self.rt.block_on(async {
            raw.find_one(doc! { "data": { "$exists": true } })
                .await
                .ok()
                .flatten()
                .is_some()
        });
        if !has_old {
            return;
        }

        tinfo!("mongodb", "Migrating old nested format to flat format...");
        self.rt.block_on(async {
            let mut cursor = raw
                .find(doc! { "data": { "$exists": true } })
                .await
                .expect("Failed to query old format docs");

            let mut flat_docs = Vec::new();
            while let Some(old_doc) = cursor.try_next().await.unwrap_or(None) {
                let date = old_doc.get_str("date").ok().map(String::from);
                let data = old_doc.get_document("data").ok().cloned();
                if let (Some(date), Some(data)) = (date, data) {
                    for (key, value) in data.iter() {
                        if let Some(count) = value.as_i64() {
                            flat_docs.push(doc! {
                                "date": &date,
                                "key": key,
                                "count": count,
                            });
                        }
                    }
                }
            }

            if !flat_docs.is_empty() {
                raw.insert_many(flat_docs)
                    .await
                    .expect("Failed to insert migrated flat docs");
                raw.delete_many(doc! { "data": { "$exists": true } })
                    .await
                    .expect("Failed to delete old format docs");
                tinfo!("mongodb", "Migration complete.");
            }
        });
    }''',
'''    fn migrate_old_format(&self) {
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
                        ReplaceOptions::builder().upsert(true).build(),
                    )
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
    }'''))

# R6 get_stats_for_day
repls.append(("R6",
'''    fn get_stats_for_day(&self, date_str: &str) -> Result<HashMap<String, u64>, String> {
        if self.sync.is_some() {
            return self.get_stats_for_day_secure(date_str);
        }
        let collection = self.flat_collection();
        let filter = doc! { "date": date_str };
        self.rt.block_on(async {
            let mut cursor = collection
                .find(filter)
                .await
                .map_err(|e| format!("query day stats: {e}"))?;
            let mut result = HashMap::new();
            while let Some(stat) = cursor
                .try_next()
                .await
                .map_err(|e| format!("cursor: {e}"))?
            {
                result.insert(stat.key, stat.count);
            }
            Ok(result)
        })
    }''',
'''    fn get_stats_for_day(&self, date_str: &str) -> Result<HashMap<String, u64>, String> {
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
    }'''))

# R8 get_daily_totals (exact, matched before)
repls.append(("R8",
'''    fn get_daily_totals(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> Result<Vec<(String, u64)>, String> {
        if self.sync.is_some() {
            return self.get_daily_totals_secure(start_date, end_date);
        }
        let raw = self.raw_collection();
        let pipeline = vec![
            doc! { "$match": { "date": { "$gte": start_date, "$lte": end_date } } },
            doc! { "$group": { "_id": "$date", "total": { "$sum": "$count" } } },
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
    }''',
'''    fn get_daily_totals(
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
    }'''))

# R9 upsert_day_stats (exact, matched before)
repls.append(("R9",
'''    fn upsert_day_stats(&self, date_str: &str, data: &HashMap<String, u64>) -> Result<(), String> {
        if self.sync.is_some() {
            return self.upsert_day_stats_secure(date_str, data);
        }
        let raw = self.raw_collection();
        let ns = raw.namespace();
        let client = &self.client;
        let t0 = Instant::now();
        let key_count = data.len();
        let is_empty = data.is_empty();
        self.rt.block_on(async {
            if data.is_empty() {
                raw.delete_many(doc! { "date": date_str })
                    .await
                    .map_err(|e| format!("delete day stats: {e}"))?;
            } else {
                let mut models: Vec<WriteModel> = Vec::with_capacity(1 + key_count);

                models.push(
                    DeleteManyModel::builder()
                        .namespace(ns.clone())
                        .filter(doc! { "date": date_str })
                        .build()
                        .into(),
                );

                for (key, count) in data.iter() {
                    models.push(
                        InsertOneModel::builder()
                            .namespace(ns.clone())
                            .document(doc! {
                                "date": date_str,
                                "key": key,
                                "count": *count as i64,
                            })
                            .build()
                            .into(),
                    );
                }

                client
                    .bulk_write(models)
                    .await
                    .map_err(|e| format!("upsert day stats: {e}"))?;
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
    }''',
'''    fn upsert_day_stats(&self, date_str: &str, data: &HashMap<String, u64>) -> Result<(), String> {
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
                        ReplaceOptions::builder().upsert(true).build(),
                    )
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
    }'''))

# R10 merge_incremental_stats (exact, matched before)
repls.append(("R10",
'''    fn merge_incremental_stats(
        &self,
        date_str: &str,
        data: &HashMap<String, u64>,
    ) -> Result<(), String> {
        if self.sync.is_some() {
            return self.merge_incremental_stats_secure(date_str, data);
        }
        let raw = self.raw_collection();
        let ns = raw.namespace();
        let client = &self.client;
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
            let models: Vec<WriteModel> = data
                .iter()
                .map(|(key, count)| {
                    UpdateOneModel::builder()
                        .namespace(ns.clone())
                        .filter(doc! { "date": date_str, "key": key })
                        .update(doc! { "$inc": { "count": *count as i64 } })
                        .upsert(true)
                        .build()
                        .into()
                })
                .collect();

            client
                .bulk_write(models)
                .await
                .map_err(|e| format!("merge inc stats: {e}"))?;
            let t1 = Instant::now();

            tdebug!(
                "mongodb",
                "merge_incremental_stats({}): bulk_write={:?} ({} keys)",
                date_str,
                t1 - t0,
                key_count,
            );
            Ok(())
        })
    }''',
'''    fn merge_incremental_stats(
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
                UpdateOptions::builder().upsert(true).build(),
            )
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
    }'''))

# R12 import_from_json (exact, matched before)
repls.append(("R12",
'''    fn import_from_json(&mut self, json_str: &str, mode: ImportMode) -> Result<(), String> {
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
                raw.delete_many(doc! { "date": { "$in": &dates } })
                    .await
                    .map_err(|e| format!("delete: {e}"))?;

                let docs: Vec<Document> = records_map
                    .iter()
                    .flat_map(|(date, data)| {
                        data.iter().map(move |(key, count)| {
                            doc! {
                                "date": date,
                                "key": key,
                                "count": *count as i64,
                            }
                        })
                    })
                    .collect();

                if !docs.is_empty() {
                    raw.insert_many(docs)
                        .await
                        .map_err(|e| format!("insert: {e}"))?;
                }
            } else {
                let filter = doc! { "date": { "$in": &dates } };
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
                        if let (Some(date), Some(key), Some(count)) = (
                            d.get_str("date").ok().map(String::from),
                            d.get_str("key").ok().map(String::from),
                            d.get_i64("count").ok().map(|v| v as u64),
                        ) {
                            existing_map.entry(date).or_default().insert(key, count);
                        }
                    }
                }

                raw.delete_many(doc! { "date": { "$in": &dates } })
                    .await
                    .map_err(|e| format!("delete for merge: {e}"))?;

                let docs: Vec<Document> = records_map
                    .iter()
                    .flat_map(|(date, incoming)| {
                        let mut merged = existing_map.remove(date.as_str()).unwrap_or_default();
                        for (k, v) in incoming {
                            *merged.entry(k.clone()).or_insert(0) += v;
                        }
                        merged.into_iter().map(move |(key, count)| {
                            doc! {
                                "date": date,
                                "key": key,
                                "count": count as i64,
                            }
                        })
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
    }''',
'''    fn import_from_json(&mut self, json_str: &str, mode: ImportMode) -> Result<(), String> {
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
    }'''))

# R13 get_dates (exact, matched before)
repls.append(("R13",
'''    fn get_dates(&self) -> Result<Vec<String>, String> {
        if self.sync.is_some() {
            return self.get_dates_secure();
        }
        let raw = self.raw_collection();
        let dates = self.rt.block_on(async {
            let cursor = raw
                .distinct("date", doc! {})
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
    }''',
'''    fn get_dates(&self) -> Result<Vec<String>, String> {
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
    }'''))

failed = False
for name, old, new in repls:
    cnt = text.count(old)
    if cnt != 1:
        print(f"!! [{name}] expected 1 match, found {cnt}")
        failed = True
    else:
        text = text.replace(old, new, 1)
        print(f"[ok] [{name}] replaced")

# R7 and R11 via anchor slicing (avoid whole-body exact match issues)
NEW_R7 = r'''    fn get_stats_for_range(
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
'''

NEW_R11 = r'''    fn export_to_json(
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
'''

if not failed:
    text = replace_span(text, "    fn get_stats_for_range(", "    fn get_daily_totals(", NEW_R7)
    print("[ok] [R7] anchor-replaced")
    text = replace_span(text, "    fn export_to_json(", "    fn import_from_json(", NEW_R11)
    print("[ok] [R11] anchor-replaced")

if failed:
    print("ABORT: not writing due to exact-match mismatch(es)")
else:
    with open(p, "wb") as f:
        f.write(text.replace("\n", "\r\n").encode("utf-8"))
    print("written with CRLF")
