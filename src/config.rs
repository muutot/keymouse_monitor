use std::path::PathBuf;

use crate::tinfo;
pub use keymouse_common::config::{
    DatabaseConfig, FallbackConfig, FallbackSyncMode, MongoConfig, SqliteConfig,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub enum UpdateMode {
    #[serde(rename = "diff")]
    #[default]
    Diff,
    #[serde(rename = "full")]
    Full,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub database: DatabaseConfig,
    /// Bind address. Defaults to loopback: the API exposes sensitive
    /// keystroke statistics and has no authentication, so it must not be
    /// reachable from other machines unless explicitly opted in.
    #[serde(default = "default_host")]
    pub host: String,
    pub port: u16,
    pub listener: String,
    #[serde(default = "default_save_interval")]
    pub save_interval_secs: u64,
    #[serde(default)]
    pub log: LogConfig,
    #[serde(default)]
    pub update_mode: UpdateMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogConfig {
    #[serde(default = "default_log_level")]
    pub level: String,
    #[serde(default = "default_log_file")]
    pub file: String,
    #[serde(default = "default_log_rotation")]
    pub rotation: String,
    #[serde(default = "default_log_console")]
    pub console: bool,
}

fn default_log_level() -> String {
    "info".to_string()
}
fn default_log_file() -> String {
    "logs/monitor.log".to_string()
}
fn default_log_rotation() -> String {
    "daily".to_string()
}
fn default_log_console() -> bool {
    true
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: default_log_level(),
            file: default_log_file(),
            rotation: default_log_rotation(),
            console: default_log_console(),
        }
    }
}

fn default_save_interval() -> u64 {
    60
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            database: DatabaseConfig::default(),
            host: default_host(),
            port: 5000,
            #[cfg(windows)]
            listener: "rawinput".to_string(),
            #[cfg(not(windows))]
            listener: "rdev".to_string(),
            save_interval_secs: default_save_interval(),
            log: LogConfig::default(),
            update_mode: UpdateMode::default(),
        }
    }
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Config {
    pub fn load() -> Self {
        let path = exe_dir().join("config.json");
        if path.exists() {
            let content = match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) => {
                    // Fail fast: silently falling back to defaults would point
                    // persistence at a different backend than the user
                    // configured (e.g. MongoDB -> local SQLite).
                    eprintln!(
                        "Failed to read config.json ({}). \
                         Fix or remove the file, then restart.",
                        e
                    );
                    std::process::exit(2);
                }
            };
            match serde_json::from_str(&content) {
                Ok(cfg) => cfg,
                Err(e) => {
                    eprintln!(
                        "Failed to parse config.json ({}). \
                         Fix or remove the file, then restart.",
                        e
                    );
                    std::process::exit(2);
                }
            }
        } else {
            let cfg = Self::default();
            tinfo!(
                "config",
                "No config.json found, using default configuration"
            );
            tinfo!("config", "  backend: {}", cfg.database.backend);
            tinfo!("config", "  sqlite.path: {}", cfg.database.sqlite.path);
            tinfo!(
                "config",
                "  mongodb.protocol: {}",
                cfg.database.mongodb.protocol
            );
            tinfo!(
                "config",
                "  mongodb.database: {}",
                cfg.database.mongodb.database
            );
            tinfo!("config", "  port: {}", cfg.port);
            cfg
        }
    }
}
