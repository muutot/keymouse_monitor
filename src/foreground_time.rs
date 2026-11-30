//! Foreground app usage time ("screen time"), clean-room implemented.
//!
//! This is deliberately a DIFFERENT metric from the minute-level input
//! activity journal in `analytics`. There, an "active second" needs a real
//! keystroke/click. Here, an app counts as occupied while it holds the
//! foreground, even when the user is merely reading. The two must never be
//! mixed: the UI labels them separately.
//!
//! Design (all logic written from scratch, no third-party code copied):
//!   * A 5-second tick samples the foreground process basename and the
//!     keyboard/mouse idle time.
//!   * One open row is kept in memory. When the focus changes, the machine
//!     sleeps, or the row reaches `ROLL_AFTER_SECS`, the open row is sealed
//!     (`duration_secs = ended - started`) and a new one may be opened.
//!   * Idle time beyond `IDLE_AFTER_SECS` pauses accumulation: the row is
//!     sealed at the last input instant, so leaving a window open all night
//!     does not count as eight hours of work.
//!   * A wall-clock jump of more than `SLEEP_GAP_SECS` between two ticks is
//!     treated as sleep: the previous row is sealed at the PREVIOUS tick time,
//!     never at the post-wake clock.
//!   * Crash orphans (open rows with zero duration) are removed at startup.
//!
//! Privacy: only the process basename is stored. Window titles, URLs and key
//! content are never read.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{Local, TimeZone};
use parking_lot::Mutex;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

pub const POLL_SECS: u64 = 5;
/// Force a new row after this many seconds on the same app, so stats stay at
/// most this far behind and a single long row cannot hide a mid-app focus loss
/// that the sampler missed.
pub const ROLL_AFTER_SECS: i64 = 30;
/// No input for this long pauses accumulation (Hindsight-style idle grace).
pub const IDLE_AFTER_SECS: i64 = 180;
/// A wall-clock jump larger than this between ticks counts as sleep/suspend.
pub const SLEEP_GAP_SECS: i64 = 15;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UsageRow {
    pub app: String,
    pub seconds: u64,
}

/// Category assignment for a foreground row, persisted at seal time so a
/// later mapping change does not retroactively rewrite old data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    Code,
    Browse,
    Office,
    Talk,
    Design,
    Video,
    Game,
    Other,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Code => "code",
            Category::Browse => "browse",
            Category::Office => "office",
            Category::Talk => "talk",
            Category::Design => "design",
            Category::Video => "video",
            Category::Game => "game",
            Category::Other => "other",
        }
    }
}

/// Clean-room built-in process-name → category rules. Written from scratch;
/// only well-known executable basenames, matching case-insensitively. Prefix
/// rules cover versioned names (e.g. `code-insiders.exe`).
pub fn categorize(app: &str) -> Category {
    let name = app.to_ascii_lowercase();
    let has = |needle: &str| name.contains(needle);
    // Order matters: the more specific a rule, the earlier it goes.
    if has("game") || has("steam") || has("epic") || has("minecraft") || has("godot") {
        return Category::Game;
    }
    if has("code") || has("cursor") || has("zed") || has("idea") || has("pycharm")
        || has("webstorm") || has("goland") || has("rustrover") || has("androidstudio")
        || has("dev-container") || has("terminal") || has("powershell") || has("cmd")
        || has("wsl") || has("git") || has("vim") || has("emacs") || has("xcode")
        || has("sublime") || has("atom") || has("notepad++")
    {
        return Category::Code;
    }
    if has("figma") || has("photoshop") || has("illustrator") || has("sketch")
        || has("blender") || has("canva") || has("gimp") || has("designer")
    {
        return Category::Design;
    }
    if has("chrome") || has("msedge") || has("firefox") || has("brave")
        || has("opera") || has("vivaldi") || has("safari") || has("webkit")
    {
        return Category::Browse;
    }
    if has("teams") || has("zoom") || has("slack") || has("discord")
        || has("skype") || has("wechat") || has("qq") || has("dingtalk")
        || has("feishu") || has("lark") || has("telegram") || has("whatsapp")
        || has("outlook")
    {
        return Category::Talk;
    }
    if has("vlc") || has("mpv") || has("spotify") || has("itunes")
        || has("netflix") || has("youtube") || has("potplayer") || has("wmplayer")
    {
        return Category::Video;
    }
    if has("excel") || has("word") || has("powerpnt") || has("libreoffice")
        || has("soffice") || has("wps") || has("numbers") || has("pages")
        || has("notion") || has("obsidian") || has("acrobat") || has("pdf")
    {
        return Category::Office;
    }
    Category::Other
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CategoryRow {
    pub category: String,
    pub seconds: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DayUsage {
    pub date: String,
    pub categories: Vec<CategoryRow>,
}

/// Compact backup row: foreground seconds for one app on one date. Preserves
/// both app identity and date distribution without exporting every 30s session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageBackupRow {
    pub date: String,
    pub app: String,
    pub seconds: u64,
}

#[derive(Clone, Debug, Default)]
struct OpenSession {
    app: String,
    started: i64,
    /// Last tick at which input was seen (unix seconds). Used to seal idle rows
    /// at the real last-input instant instead of the wall clock.
    last_active: i64,
}

/// Pure decision for a tick. Kept free of OS/DB calls so the state machine can
/// be unit tested on any platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    /// Same app, keep the open row; advance idle bookkeeping.
    Continue,
    /// Seal the open row and open a fresh one for `app`.
    StartNew,
    /// Seal the open row and open nothing (idle / no foreground).
    SealOnly,
}

fn decide(
    open: Option<&OpenSession>,
    app: Option<&str>,
    now: i64,
    idle_secs: i64,
) -> Decision {
    let Some(app) = app.filter(|a| !a.is_empty()) else {
        return if open.is_some() {
            Decision::SealOnly
        } else {
            Decision::Continue
        };
    };
    let Some(session) = open else {
        return if idle_secs >= IDLE_AFTER_SECS {
            // Do not open a row while already idle.
            Decision::Continue
        } else {
            Decision::StartNew
        };
    };
    if session.app != app {
        return Decision::StartNew;
    }
    if now.saturating_sub(session.started) >= ROLL_AFTER_SECS {
        return Decision::StartNew;
    }
    if idle_secs >= IDLE_AFTER_SECS {
        return Decision::SealOnly;
    }
    Decision::Continue
}

/// Persisted usage store. One SQLite file, independent of the input journal so
/// adding this feature cannot corrupt or migrate existing databases.
pub struct UsageStore {
    conn: Mutex<Connection>,
}

impl UsageStore {
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS app_sessions (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 started_at INTEGER NOT NULL,
                 ended_at INTEGER NOT NULL,
                 duration_secs INTEGER NOT NULL,
                 local_date TEXT NOT NULL,
                 process_name TEXT NOT NULL,
                 category TEXT NOT NULL DEFAULT 'other'
             );
             CREATE INDEX IF NOT EXISTS idx_fg_date ON app_sessions(local_date);",
        )
        .map_err(|e| e.to_string())?;
        // Migrate databases created before categories existed. Backfill using
        // the same built-in rules so old rows become classifiable too.
        let has_category: u32 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('app_sessions') WHERE name='category'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if has_category == 0 {
            conn.execute(
                "ALTER TABLE app_sessions ADD COLUMN category TEXT NOT NULL DEFAULT 'other'",
                [],
            )
            .map_err(|e| e.to_string())?;
            let rows: Vec<(i64, String)> = {
                let mut stmt = conn
                    .prepare("SELECT id, process_name FROM app_sessions")
                    .map_err(|e| e.to_string())?;
                let mapped = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(|e| e.to_string())?;
                let collected: Result<Vec<_>, _> = mapped.collect();
                collected.map_err(|e| e.to_string())?
            };
            for (id, name) in rows {
                conn.execute(
                    "UPDATE app_sessions SET category=?1 WHERE id=?2",
                    params![categorize(&name).as_str(), id],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        // A process killed mid-session leaves a zero-length open row. Duration
        // is only meaningful once sealed, so drop those at startup.
        conn.execute(
            "DELETE FROM app_sessions WHERE duration_secs <= 0 AND ended_at = started_at",
            [],
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Insert a fresh zero-duration row and return its id.
    fn insert_open(&self, app: &str, at: i64) -> Result<i64, String> {
        let date = date_of(at);
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO app_sessions(started_at, ended_at, duration_secs, local_date, process_name, category)
             VALUES(?1,?2,0,?3,?4,?5)",
            params![at, at, date, app, categorize(app).as_str()],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    /// Seal an open row with the given end instant and duration.
    fn seal(&self, id: i64, end: i64, secs: i64) -> Result<(), String> {
        let conn = self.conn.lock();
        if secs <= 0 {
            // Nothing to record; remove the orphan rather than keep zero data.
            conn.execute("DELETE FROM app_sessions WHERE id=?1", params![id])
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        conn.execute(
            "UPDATE app_sessions SET ended_at=?1, duration_secs=?2 WHERE id=?3",
            params![end, secs, id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Aggregate foreground seconds per app over `[start, end]` (inclusive dates).
    pub fn report(&self, start: &str, end: &str) -> Result<Vec<UsageRow>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT process_name, SUM(duration_secs) FROM app_sessions
                 WHERE local_date BETWEEN ?1 AND ?2 AND duration_secs > 0
                 GROUP BY process_name ORDER BY SUM(duration_secs) DESC, process_name",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![start, end], |r| {
                Ok(UsageRow {
                    app: r.get(0)?,
                    seconds: r.get::<_, i64>(1)? as u64,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    /// Aggregate foreground seconds per category over `[start, end]`.
    pub fn report_by_category(&self, start: &str, end: &str) -> Result<Vec<CategoryRow>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT category, SUM(duration_secs) FROM app_sessions
                 WHERE local_date BETWEEN ?1 AND ?2 AND duration_secs > 0
                 GROUP BY category ORDER BY SUM(duration_secs) DESC, category",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![start, end], |r| {
                Ok(CategoryRow {
                    category: r.get(0)?,
                    seconds: r.get::<_, i64>(1)? as u64,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    /// Per-day, per-category seconds over `[start, end]`, one entry per day
    /// that has data. Feeds the weekly/monthly stacked bars.
    pub fn report_by_date(&self, start: &str, end: &str) -> Result<Vec<DayUsage>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT local_date, category, SUM(duration_secs) FROM app_sessions
                 WHERE local_date BETWEEN ?1 AND ?2 AND duration_secs > 0
                 GROUP BY local_date, category ORDER BY local_date, category",
            )
            .map_err(|e| e.to_string())?;
        let raw = stmt
            .query_map(params![start, end], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? as u64))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut by_date: HashMap<String, Vec<CategoryRow>> = HashMap::new();
        for (date, category, seconds) in raw {
            by_date.entry(date).or_default().push(CategoryRow { category, seconds });
        }
        let mut days: Vec<_> = by_date
            .into_iter()
            .map(|(date, categories)| DayUsage { date, categories })
            .collect();
        days.sort_by(|a, b| a.date.cmp(&b.date));
        Ok(days)
    }

    /// Full snapshot for backup, aggregated per (date, app) and excluding
    /// still-open (zero duration) rows.
    pub fn snapshot(&self) -> Result<Vec<UsageBackupRow>, String> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare(
                "SELECT local_date, process_name, SUM(duration_secs) FROM app_sessions
                 WHERE duration_secs > 0
                 GROUP BY local_date, process_name
                 ORDER BY local_date, process_name",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(UsageBackupRow {
                    date: r.get(0)?,
                    app: r.get(1)?,
                    seconds: r.get::<_, i64>(2)? as u64,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    /// Idempotent restore: replace all rows with the backup's (date, app) data.
    pub fn replace_import(&self, rows: &[UsageBackupRow]) -> Result<(), String> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM app_sessions", []).map_err(|e| e.to_string())?;
        for row in rows {
            chrono::NaiveDate::parse_from_str(&row.date, "%Y-%m-%d")
                .map_err(|_| "前台时长记录日期无效".to_string())?;
            if row.seconds > i64::MAX as u64 || row.app.len() > 512 {
                return Err("前台时长记录无效".into());
            }
            tx.execute(
                "INSERT INTO app_sessions(started_at, ended_at, duration_secs, local_date, process_name, category)
                 VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    0i64,
                    row.seconds as i64,
                    row.seconds as i64,
                    row.date,
                    row.app,
                    categorize(&row.app).as_str()
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    }
}

fn date_of(epoch_secs: i64) -> String {
    Local
        .timestamp_opt(epoch_secs, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// Runtime sampler: owns the open session, the store, and the stop flag.
pub struct Sampler {
    store: UsageStore,
    open: Mutex<OpenSession>,
    /// Row id of the currently open DB row, if any.
    row_id: Mutex<Option<i64>>,
    /// Wall clock of the previous tick, for sleep-gap detection.
    prev_tick: Mutex<Option<i64>>,
    running: Arc<AtomicBool>,
}

impl Sampler {
    pub fn new(path: &Path) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            store: UsageStore::open(path)?,
            open: Mutex::new(OpenSession::default()),
            row_id: Mutex::new(None),
            prev_tick: Mutex::new(None),
            running: Arc::new(AtomicBool::new(false)),
        }))
    }

    /// One tick. `now` is injected so the whole flow is testable; `app` and
    /// `idle_secs` come from the OS adapter (or from tests).
    pub fn tick(&self, app: Option<&str>, idle_secs: i64, now: i64) -> Result<(), String> {
        let mut open = self.open.lock();
        let mut row_id = self.row_id.lock();
        let mut prev_tick = self.prev_tick.lock();

        // Sleep/suspend: seal at the PREVIOUS tick, not the post-wake clock.
        let slept = prev_tick
            .map(|p| now.saturating_sub(p) > SLEEP_GAP_SECS)
            .unwrap_or(false);
        let snapshot = open.clone();
        let has_open = !snapshot.app.is_empty();
        if slept {
            if let Some(id) = *row_id {
                if has_open {
                    let seal_at = prev_tick.unwrap_or(snapshot.started);
                    let secs = seal_at.saturating_sub(snapshot.started);
                    self.store.seal(id, seal_at, secs)?;
                }
                *row_id = None;
            }
            *open = OpenSession::default();
            *prev_tick = Some(now);
            return Ok(());
        }
        *prev_tick = Some(now);

        match decide(if has_open { Some(&snapshot) } else { None }, app, now, idle_secs) {
            Decision::Continue => {
                if idle_secs < IDLE_AFTER_SECS {
                    open.last_active = now;
                }
                Ok(())
            }
            Decision::SealOnly | Decision::StartNew => {
                if let Some(id) = *row_id {
                    if has_open {
                        // If idle, seal at the last input instant rather than now.
                        let seal_at = if idle_secs >= IDLE_AFTER_SECS {
                            snapshot.last_active.max(snapshot.started)
                        } else {
                            now
                        };
                        let secs = seal_at.saturating_sub(snapshot.started);
                        self.store.seal(id, seal_at, secs)?;
                    }
                }
                *row_id = None;
                *open = OpenSession::default();
                if decide(None, app, now, idle_secs) == Decision::StartNew {
                    let name = app.unwrap_or_default().to_string();
                    let id = self.store.insert_open(&name, now)?;
                    *row_id = Some(id);
                    *open = OpenSession {
                        app: name,
                        started: now,
                        last_active: now,
                    };
                }
                Ok(())
            }
        }
    }

    /// Seal the still-open row on shutdown so the last segment is not lost.
    pub fn finish(&self) -> Result<(), String> {
        let mut open = self.open.lock();
        let mut row_id = self.row_id.lock();
        let snapshot = open.clone();
        if let Some(id) = *row_id {
            if !snapshot.app.is_empty() {
                let now = now_secs();
                let secs = now.saturating_sub(snapshot.started);
                self.store.seal(id, now, secs)?;
            }
            *row_id = None;
        }
        *open = OpenSession::default();
        Ok(())
    }

    /// Spawn a background 5-second sampler. Stops on the returned flag.
    pub fn spawn(self: &Arc<Self>) -> Arc<AtomicBool> {
        let flag = self.running.clone();
        flag.store(true, Ordering::Relaxed);
        let sampler = self.clone();
        std::thread::spawn(move || {
            while sampler.running.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(POLL_SECS));
                if !sampler.running.load(Ordering::Relaxed) {
                    break;
                }
                let app = foreground_app();
                let idle = idle_seconds();
                if let Err(e) = sampler.tick(app.as_deref(), idle, now_secs()) {
                    // Keep sampling; a single DB hiccup must not kill the loop.
                    eprintln!("foreground_time tick failed: {e}");
                }
            }
            let _ = sampler.finish();
        });
        flag
    }

    pub fn report(&self, start: &str, end: &str) -> Result<Vec<UsageRow>, String> {
        self.store.report(start, end)
    }
    pub fn report_by_category(&self, start: &str, end: &str) -> Result<Vec<CategoryRow>, String> {
        self.store.report_by_category(start, end)
    }
    pub fn report_by_date(&self, start: &str, end: &str) -> Result<Vec<DayUsage>, String> {
        self.store.report_by_date(start, end)
    }
    pub fn snapshot(&self) -> Result<Vec<UsageBackupRow>, String> {
        self.store.snapshot()
    }
    pub fn replace_import(&self, rows: &[UsageBackupRow]) -> Result<(), String> {
        self.store.replace_import(rows)
    }
}

pub fn now_secs() -> i64 {
    chrono::Local::now().timestamp()
}

/// Sample the current foreground process basename. Off Windows there is no
/// native hook here, so it returns `None` and no time is accumulated.
#[cfg(windows)]
pub fn foreground_app() -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HWND};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    unsafe {
        let hwnd: HWND = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 || size == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..size as usize]);
        std::path::Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
    }
}

#[cfg(not(windows))]
pub fn foreground_app() -> Option<String> {
    None
}

/// Keyboard/mouse idle seconds via GetLastInputInfo. Returns a large value on
/// failure so a broken query never inflates usage.
#[cfg(windows)]
pub fn idle_seconds() -> i64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    unsafe {
        let mut li: LASTINPUTINFO = std::mem::zeroed();
        li.cbSize = std::mem::size_of::<LASTINPUTINFO>() as u32;
        if GetLastInputInfo(&mut li) == 0 {
            return i64::MAX / 4;
        }
        let now = GetTickCount();
        now.wrapping_sub(li.dwTime) as i64 / 1000
    }
}

#[cfg(not(windows))]
pub fn idle_seconds() -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(app: &str, started: i64) -> OpenSession {
        OpenSession {
            app: app.into(),
            started,
            last_active: started,
        }
    }

    #[test]
    fn no_app_seals_open_and_starts_nothing() {
        let s = session("chrome.exe", 100);
        assert_eq!(decide(Some(&s), None, 105, 0), Decision::SealOnly);
    }

    #[test]
    fn focus_change_starts_new() {
        let s = session("code.exe", 100);
        assert_eq!(
            decide(Some(&s), Some("chrome.exe"), 105, 0),
            Decision::StartNew
        );
    }

    #[test]
    fn thirty_seconds_rolls_same_app() {
        let s = session("code.exe", 100);
        assert_eq!(
            decide(Some(&s), Some("code.exe"), 130, 0),
            Decision::StartNew
        );
        assert_eq!(
            decide(Some(&s), Some("code.exe"), 129, 0),
            Decision::Continue
        );
    }

    #[test]
    fn idle_seals_without_opening_new() {
        let s = session("code.exe", 100);
        assert_eq!(
            decide(Some(&s), Some("code.exe"), 105, IDLE_AFTER_SECS),
            Decision::SealOnly
        );
        assert_eq!(decide(None, Some("code.exe"), 105, IDLE_AFTER_SECS), Decision::Continue);
    }

    #[test]
    fn store_aggregates_and_reports() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_sessions (id INTEGER PRIMARY KEY AUTOINCREMENT,
             started_at INTEGER, ended_at INTEGER, duration_secs INTEGER,
             local_date TEXT, process_name TEXT, category TEXT NOT NULL DEFAULT 'other');",
        )
        .unwrap();
        let store = UsageStore {
            conn: Mutex::new(conn),
        };
        let id = store.insert_open("code.exe", 100).unwrap();
        store.seal(id, 130, 30).unwrap();
        let id2 = store.insert_open("chrome.exe", 200).unwrap();
        store.seal(id2, 210, 10).unwrap();
        let rows = store.report("0001-01-01", "9999-12-31").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].app, "code.exe");
        assert_eq!(rows[0].seconds, 30);
    }

    #[test]
    fn zero_duration_row_is_removed() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_sessions (id INTEGER PRIMARY KEY AUTOINCREMENT,
             started_at INTEGER, ended_at INTEGER, duration_secs INTEGER,
             local_date TEXT, process_name TEXT, category TEXT NOT NULL DEFAULT 'other');",
        )
        .unwrap();
        let store = UsageStore {
            conn: Mutex::new(conn),
        };
        let id = store.insert_open("code.exe", 100).unwrap();
        store.seal(id, 100, 0).unwrap();
        let rows = store.report("0001-01-01", "9999-12-31").unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn categorize_maps_common_processes() {
        assert_eq!(categorize("Code.exe"), Category::Code);
        assert_eq!(categorize("chrome.exe"), Category::Browse);
        assert_eq!(categorize("WINWORD.EXE"), Category::Office);
        assert_eq!(categorize("steam.exe"), Category::Game);
        assert_eq!(categorize("totally-unknown.exe"), Category::Other);
    }

    #[test]
    fn by_date_and_category_reports_group_correctly() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_sessions (id INTEGER PRIMARY KEY AUTOINCREMENT,
             started_at INTEGER, ended_at INTEGER, duration_secs INTEGER,
             local_date TEXT, process_name TEXT, category TEXT NOT NULL DEFAULT 'other');",
        )
        .unwrap();
        let store = UsageStore {
            conn: Mutex::new(conn),
        };
        let a = store.insert_open("code.exe", 100).unwrap();
        store.seal(a, 160, 60).unwrap();
        let b = store.insert_open("chrome.exe", 200).unwrap();
        store.seal(b, 230, 30).unwrap();
        let by_date = store.report_by_date("0001-01-01", "9999-12-31").unwrap();
        assert_eq!(by_date.len(), 1); // same synthetic date
        let cats = store.report_by_category("0001-01-01", "9999-12-31").unwrap();
        assert_eq!(cats.len(), 2);
        assert_eq!(cats[0].category, "code");
        assert_eq!(cats[0].seconds, 60);
    }

    #[test]
    fn snapshot_and_import_roundtrip_preserves_date_and_app() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE app_sessions (id INTEGER PRIMARY KEY AUTOINCREMENT,
             started_at INTEGER, ended_at INTEGER, duration_secs INTEGER,
             local_date TEXT, process_name TEXT, category TEXT NOT NULL DEFAULT 'other');",
        )
        .unwrap();
        let store = UsageStore {
            conn: Mutex::new(conn),
        };
        let id = store.insert_open("code.exe", 100).unwrap();
        store.seal(id, 160, 60).unwrap();
        let snap = store.snapshot().unwrap();
        assert_eq!(snap.len(), 1);
        store.replace_import(&snap).unwrap();
        store.replace_import(&snap).unwrap(); // idempotent
        let rows = store.report("0001-01-01", "9999-12-31").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].seconds, 60);
    }
}
