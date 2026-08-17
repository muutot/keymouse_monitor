use std::borrow::Cow;
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

use parking_lot::RwLock;
use rdev::EventType;
use tokio::sync::watch;

use crate::app_monitor::AppMonitor;
use crate::data::{EventKind, MonitorData};
use keymouse_common::maps;

pub struct CallbackData {
    pub data: Arc<RwLock<MonitorData>>,
    pub change_tx: watch::Sender<()>,
    pub client_count: Arc<AtomicUsize>,
    /// Shared foreground-app tracker; read on every event to attribute the
    /// key/click to the application it happened in.
    pub app_monitor: Arc<AppMonitor>,
}

pub fn process_event(event_type: &EventType, cb: &CallbackData) {
    let (key_name, kind): (Option<Cow<'static, str>>, EventKind) = match event_type {
        EventType::KeyRelease(key) => (maps::key_to_string(key), EventKind::Keyboard),
        EventType::ButtonPress(button) => (maps::button_to_string(button), EventKind::MouseClick),
        EventType::Wheel { delta_x, delta_y } => {
            // Scroll direction is counted but does NOT feed the click/key
            // rate peaks (per project scope: we track clicks, not scroll
            // distance).
            if *delta_y > 0 {
                (Some(Cow::Borrowed("mouse_scroll_up")), EventKind::Other)
            } else if *delta_y < 0 {
                (Some(Cow::Borrowed("mouse_scroll_down")), EventKind::Other)
            } else if *delta_x > 0 {
                (Some(Cow::Borrowed("scroll_right_dir")), EventKind::Other)
            } else if *delta_x < 0 {
                (Some(Cow::Borrowed("scroll_left_dir")), EventKind::Other)
            } else {
                (None, EventKind::Other)
            }
        }
        _ => (None, EventKind::Other),
    };

    if let Some(ref name) = key_name {
        let app = cb.app_monitor.current_app();
        cb.data.write().record_event(name, kind, app.as_str());
        if cb.client_count.load(Ordering::Relaxed) > 0 {
            cb.change_tx.send_modify(|_| ());
        }
    }
}

