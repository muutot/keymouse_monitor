//! Verify actual SQLite write access before starting a collector. An open
//! connection/SELECT/WAL pragma alone can succeed on a read-only database.
pub(crate) fn verify_writable(conn: &rusqlite::Connection, path: &str) -> Result<(), String> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| format!("数据库 {path} 无法读取版本：{e}"))?;
    let transaction = conn
        .unchecked_transaction()
        .map_err(|e| format!("数据库 {path} 无法开始写入检查：{e}"))?;
    // Rewriting the same header value forces a real write, but the transaction
    // is rolled back. No test table or permanent metadata is left behind.
    transaction.execute_batch(&format!("PRAGMA user_version={version}"))
        .map_err(|e| format!("数据库 {path} 不可写：{e}。请检查目录权限和进程完整性级别；不会清空或替换已有数据库。"))?;
    transaction
        .rollback()
        .map_err(|e| format!("数据库 {path} 写入检查回滚失败：{e}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn probe_preserves_schema_data_and_user_version() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA user_version=17; CREATE TABLE data(n); INSERT INTO data VALUES(4)")
            .unwrap();
        verify_writable(&c, ":memory:").unwrap();
        assert_eq!(
            c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            17
        );
        assert_eq!(
            c.query_row("SELECT n FROM data", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            4
        );
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
    #[test]
    fn rejects_readonly_before_collection_starts() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA query_only=ON").unwrap();
        assert!(verify_writable(&c, "read-only.sqlite")
            .unwrap_err()
            .contains("不可写"));
    }
}
