//! Desktop reminders for timed to-dos.
//!
//! Scheduling is deadline-driven, not polling: the loop computes the soonest
//! future reminder moment from the current list and sleeps exactly until then
//! (or until the list changes). An idle todo list therefore costs zero wake-ups
//! — which is what the "tray mode stays event-driven" rule in AGENTS.md asks
//! for, and why this does not reuse a fixed-interval timer.
//!
//! Reminder bookkeeping is kept in memory only. A restart never replays past
//! moments: only reminders due within a short grace window around now fire, so
//! a reopened app stays quiet about deadlines that elapsed while it was closed.
//! Persisting "already notified" markers would risk swallowing real reminders
//! if the wall clock moved backwards, so that trade-off is deliberately avoided.

use std::sync::Arc;
use std::time::Duration;

use chrono::{Local, NaiveDate, NaiveTime, TimeZone};
use tokio::sync::mpsc;

use crate::todo::{TodoItem, TodoStore};
use crate::twarn;

/// How early a due-time reminder fires before the deadline.
pub const DEFAULT_LEAD_MINUTES: u64 = 15;
/// Guard against a pathological sleep length (and keep the wake-up cheap).
const MAX_SLEEP: Duration = Duration::from_secs(24 * 60 * 60);
/// Minimum sleep so a burst of list changes cannot spin the loop.
const MIN_SLEEP: Duration = Duration::from_millis(250);
/// Only fire moments within this many seconds *before* now. Anything older was
/// missed while the app was closed (or across a restart) and must not replay.
const STALE_GRACE_SECS: i64 = 90;

/// One reminder the user should see.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    pub title: String,
    pub body: String,
    /// Set when the reminder refers to a single item, so the click can open it.
    pub todo_id: Option<String>,
}

/// The exact moment a due-date/due-time pair points at, in local time.
/// A date without a time means the end of that day, matching how the UI treats
/// "截止日期算到当天结束".
pub fn due_at(item: &TodoItem) -> Option<i64> {
    let date = item.due_date.as_deref()?;
    let day = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let time = match item.due_time.as_deref() {
        Some(raw) => NaiveTime::parse_from_str(raw, "%H:%M:%S")
            .or_else(|_| NaiveTime::parse_from_str(raw, "%H:%M"))
            .ok()?,
        None => NaiveTime::from_hms_opt(23, 59, 0)?,
    };
    let naive = day.and_time(time);
    Local
        .from_local_datetime(&naive)
        .single()
        .map(|at| at.timestamp())
}

/// Text for a single item's reminder. `lead` is how many minutes ahead of the
/// deadline this is firing, which changes both the wording and the urgency.
pub fn item_reminder(item: &TodoItem, lead_minutes: u64) -> Reminder {
    let due = format_due(item);
    let body = if lead_minutes == 0 {
        format!("已到截止时间（{due}）")
    } else {
        format!("还有 {lead_minutes} 分钟到截止时间（{due}）")
    };
    let title = if item.priority >= 3 {
        format!("高优先级 · {}", item.title)
    } else {
        item.title.clone()
    };
    Reminder {
        title,
        body,
        todo_id: Some(item.id.clone()),
    }
}

fn lead_seconds_for(item: &TodoItem, global_seconds: i64) -> i64 {
    item.reminder_lead_seconds
        .map(|s| s as i64)
        .unwrap_or(global_seconds)
}

/// The next moment this loop must wake for, given what has already fired.
/// `None` means "nothing scheduled" — the loop then waits for a list change
/// only, which is the zero-wake-up idle case.
pub fn next_wake(
    items: &[TodoItem],
    now: i64,
    lead_seconds: i64,
    fired: &FiredSet,
) -> Option<i64> {
    let mut soonest: Option<i64> = None;
    for item in items.iter().filter(|item| !item.done) {
        let Some(at) = due_at(item) else { continue };
        let lead = lead_seconds_for(item, lead_seconds);
        for moment in [at - lead, at] {
            // A moment already in the past is not schedulable: it either fired
            // already or was skipped (e.g. the app was closed), and waking for
            // it would spin.
            if moment <= now || fired.contains(&item.id, moment) {
                continue;
            }
            soonest = Some(match soonest {
                Some(current) => current.min(moment),
                None => moment,
            });
        }
    }
    soonest
}

/// Reminders that are due exactly at `now` and have not fired yet.
pub fn due_reminders(
    items: &[TodoItem],
    now: i64,
    lead_seconds: i64,
    fired: &mut FiredSet,
) -> Vec<Reminder> {
    let mut out = Vec::new();
    for item in items.iter().filter(|item| !item.done) {
        let Some(at) = due_at(item) else { continue };
        let lead = lead_seconds_for(item, lead_seconds);
        for (moment, lead_minutes) in [(at - lead, (lead / 60) as u64), (at, 0)] {
            // A moment older than the grace window already elapsed while the
            // app was closed or across a restart — never replay it.
            if moment > now || now - moment > STALE_GRACE_SECS || fired.contains(&item.id, moment) {
                continue;
            }
            fired.insert(&item.id, moment);
            out.push(item_reminder(item, lead_minutes));
        }
    }
    out
}

/// Which (todo, moment) pairs have already fired in this process.
#[derive(Default)]
pub struct FiredSet {
    seen: std::collections::HashSet<(String, i64)>,
}

impl FiredSet {
    fn contains(&self, id: &str, moment: i64) -> bool {
        self.seen.contains(&(id.to_string(), moment))
    }
    fn insert(&mut self, id: &str, moment: i64) {
        self.seen.insert((id.to_string(), moment));
    }
    /// Drop entries whose moment is far in the past so the set cannot grow
    /// without bound over a long session.
    pub fn prune(&mut self, now: i64) {
        let horizon = now - 7 * 24 * 60 * 60;
        self.seen.retain(|(_, moment)| *moment >= horizon);
    }
}

fn format_due(item: &TodoItem) -> String {
    match (item.due_date.as_deref(), item.due_time.as_deref()) {
        (Some(date), Some(time)) => format!("{date} {time}"),
        (Some(date), None) => date.to_string(),
        _ => "无截止日期".to_string(),
    }
}

/// Handle used by commands to nudge the scheduler after the list changed.
#[derive(Clone)]
pub struct ReminderWake(mpsc::Sender<()>);

impl ReminderWake {
    pub fn new(tx: mpsc::Sender<()>) -> Self {
        Self(tx)
    }
    /// Ask the loop to re-read the list and recompute its next wake-up.
    pub fn poke(&self) {
        // A full channel already means "a wake is pending", so a failed send is
        // not an error worth surfacing.
        let _ = self.0.try_send(());
    }
}

/// The reminder loop body. Kept separate from spawning so this crate stays free
/// of any framework dependency (it is a plain library), and so a caller that
/// has no reactor in scope can decide how to start it: `tokio::spawn` panics
/// outside a runtime context, which is exactly Tauri's synchronous `setup`.
pub async fn run<F>(
    store: Arc<TodoStore>,
    lead_minutes: u64,
    mut rx: mpsc::Receiver<()>,
    notify: F,
) where
    F: Fn(Reminder),
{
    {
        let lead_seconds = (lead_minutes * 60) as i64;
        let mut fired = FiredSet::default();
        // No startup replay: deadlines that elapsed while the app was closed
        // stay silent. Only moments arriving from now on produce a reminder.
        loop {
            let items = store.list();
            let now = Local::now().timestamp();
            fired.prune(now);
            for reminder in due_reminders(&items, now, lead_seconds, &mut fired) {
                notify(reminder);
            }
            let sleep = match next_wake(&items, Local::now().timestamp(), lead_seconds, &fired) {
                Some(at) => {
                    let delta = at - Local::now().timestamp();
                    Duration::from_secs(delta.max(0) as u64).clamp(MIN_SLEEP, MAX_SLEEP)
                }
                // Nothing scheduled: sleep only until the list changes. The
                // long cap keeps this branch from ever being a busy loop even if
                // a poke is lost.
                None => MAX_SLEEP,
            };
            tokio::select! {
                _ = tokio::time::sleep(sleep) => {},
                poke = rx.recv() => {
                    if poke.is_none() {
                        twarn!("todo", "提醒循环的唤醒通道已关闭，退出");
                        return;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, date: Option<&str>, time: Option<&str>) -> TodoItem {
        TodoItem {
            id: id.to_string(),
            title: format!("任务 {id}"),
            notes: String::new(),
            done: false,
            created_at: "2026-12-09T09:00:00+08:00".to_string(),
            done_at: None,
            due_date: date.map(str::to_string),
            due_time: time.map(str::to_string),
            repeat_rule: None,
            duration_minutes: None,
            reminder_lead_seconds: None,
            priority: 0,
            tags: Vec::new(),
            parent_id: None,
            progress: Vec::new(),
        }
    }

    #[test]
    fn due_at_uses_end_of_day_without_a_time() {
        let with_time = item("a", Some("2026-12-10"), Some("18:00"));
        let date_only = item("b", Some("2026-12-10"), None);
        let a = due_at(&with_time).unwrap();
        let b = due_at(&date_only).unwrap();
        assert!(b > a, "没有截止时间的条目按当天结束算");
        assert_eq!(b - a, (5 * 60 + 59) * 60, "23:59 减 18:00");
    }

    #[test]
    fn due_at_is_none_without_a_date_or_with_garbage() {
        assert!(due_at(&item("a", None, None)).is_none());
        assert!(due_at(&item("b", Some("2026-02-30"), None)).is_none());
        assert!(due_at(&item("c", Some("2026-12-10"), Some("25:00"))).is_none());
    }

    #[test]
    fn next_wake_picks_the_soonest_future_moment() {
        let late = item("late", Some("2026-12-20"), Some("09:00"));
        let soon = item("soon", Some("2026-12-10"), Some("18:00"));
        // Anchor "now" ten days before the soon item so both moments are still
        // in the future and the choice between them is meaningful.
        let soon_at = due_at(&soon).unwrap();
        let now = soon_at - 10 * 86400;
        assert_eq!(
            next_wake(&[late, soon], now, 0, &FiredSet::default()),
            Some(soon_at),
            "应选最近的那个将来时刻"
        );
    }

    #[test]
    fn next_wake_accounts_for_the_lead_window() {
        let target = item("a", Some("2026-12-10"), Some("18:00"));
        let at = due_at(&target).unwrap();
        let now = at - 3600;
        assert_eq!(
            next_wake(&[target.clone()], now, 900, &FiredSet::default()),
            Some(at - 900),
            "有预告窗口时先唤醒在预告时刻"
        );
        assert_eq!(
            next_wake(&[target], at - 600, 900, &FiredSet::default()),
            Some(at),
            "预告已过则应直接排到截止时刻"
        );
    }

    #[test]
    fn per_task_lead_overrides_global_window() {
        let mut target = item("a", Some("2026-12-10"), Some("18:00"));
        target.reminder_lead_seconds = Some(3600);
        let at = due_at(&target).unwrap();
        // Global 900s (15min) must yield to the task's own 3600s (60min).
        // Anchor now 2h before due so both lead moments are still in the future.
        assert_eq!(
            next_wake(&[target.clone()], at - 7200, 900, &FiredSet::default()),
            Some(at - 3600),
            "任务级提前量应覆盖全局设置"
        );
        // A second task without an override still uses the global lead.
        let plain = item("b", Some("2026-12-12"), Some("18:00"));
        let at_b = due_at(&plain).unwrap();
        assert_eq!(
            next_wake(&[plain], at_b - 1800, 900, &FiredSet::default()),
            Some(at_b - 900),
            "未设提前量的任务沿用全局设置"
        );
    }

    #[test]
    fn next_wake_skips_done_and_past_items() {
        let mut done = item("done", Some("2026-12-10"), Some("18:00"));
        done.done = true;
        let past = item("past", Some("2020-01-01"), Some("09:00"));
        let now = Local::now().timestamp();
        assert_eq!(
            next_wake(&[done, past], now, 0, &FiredSet::default()),
            None,
            "已完成与已过去的时刻都不该唤醒"
        );
    }

    #[test]
    fn next_wake_is_none_for_an_empty_list() {
        assert_eq!(
            next_wake(&[], Local::now().timestamp(), 900, &FiredSet::default()),
            None
        );
    }

    #[test]
    fn stale_past_moments_are_not_replayed() {
        let now = Local::now();
        let recent = (now - chrono::Duration::seconds(10)).format("%Y-%m-%d").to_string();
        let recent_t = (now - chrono::Duration::seconds(10)).format("%H:%M").to_string();
        let just_now = item("just", Some(&recent), Some(&recent_t));
        let old = item("old", Some("2020-01-01"), Some("09:00"));
        let mut fired = FiredSet::default();
        let reminders = due_reminders(&[old.clone(), just_now.clone()], now.timestamp(), 0, &mut fired);
        assert_eq!(reminders.len(), 1, "只发刚到点的，过期很久的不补发");
        assert_eq!(reminders[0].todo_id.as_deref(), Some("just"));
    }

    #[test]
    fn fired_moments_are_not_replayed() {
        let target = item("a", Some("2026-12-10"), Some("18:00"));
        let at = due_at(&target).unwrap();
        let mut fired = FiredSet::default();
        // Pretend the deadline has just arrived.
        let first = due_reminders(&[target.clone()], at, 0, &mut fired);
        assert_eq!(first.len(), 1, "到点应提醒一次");
        let second = due_reminders(&[target], at, 0, &mut fired);
        assert!(second.is_empty(), "同一个时刻不应重复提醒");
    }

    #[test]
    fn lead_reminder_and_deadline_reminder_are_separate() {
        let target = item("a", Some("2026-12-10"), Some("18:00"));
        let at = due_at(&target).unwrap();
        let mut fired = FiredSet::default();
        let early = due_reminders(&[target.clone()], at - 900, 900, &mut fired);
        assert_eq!(early.len(), 1);
        assert!(early[0].body.contains("15 分钟"));
        let on_time = due_reminders(&[target], at, 900, &mut fired);
        assert_eq!(on_time.len(), 1, "预告与到点是两个独立提醒");
        assert!(on_time[0].body.contains("已到截止时间"));
    }

    #[test]
    fn high_priority_reminder_is_labelled() {
        let mut high = item("a", Some("2026-12-10"), Some("18:00"));
        high.priority = 3;
        assert!(item_reminder(&high, 15).title.starts_with("高优先级"));
        assert!(!item_reminder(&item("b", Some("2026-12-10"), None), 15)
            .title
            .starts_with("高优先级"));
    }

    #[test]
    fn prune_drops_long_past_moments() {
        let now = Local::now().timestamp();
        let mut fired = FiredSet::default();
        fired.insert("old", now - 30 * 86400);
        fired.insert("recent", now - 60);
        fired.prune(now);
        assert!(!fired.contains("old", now - 30 * 86400));
        assert!(fired.contains("recent", now - 60));
    }
}
