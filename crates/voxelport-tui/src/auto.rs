//! Automatic backups and auto-sleep: when each should happen. The same rules as the window app (backupservice.rs and
//! the SleepSchedule in voxelport-core), kept as plain logic here so it is testable; run.rs does the actual work.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use voxelport_core::backups::{self, BackupSettings};
use voxelport_core::server_process::{strip_log_prefix, ServerProcess};
use voxelport_core::sleep::SleepSettings;
use voxelport_core::profiles;

use crate::jobs;

/// How often the schedules are checked.
pub const CHECK_EVERY: Duration = Duration::from_secs(20);
/// How long a running server gets to finish `save-all` before the backup copies what is on disk anyway.
pub const SAVE_WAIT: Duration = Duration::from_secs(60);
/// A stop right after a backup does not need another one.
const RECENT_MS: i64 = 2 * 60 * 1000;
/// A wake-up start is tried at most this often, so a player hammering a crashing server cannot loop it.
pub const WAKE_RETRY_MS: i64 = 60 * 1000;

/// The choices offered in the options menu (all inside the core's allowed ranges).
pub const BACKUP_EVERY: [i64; 6] = [15, 30, 60, 120, 240, 720];
pub const BACKUP_KEEP: [i64; 5] = [3, 5, 10, 20, 30];
pub const SLEEP_AFTER: [i64; 7] = [5, 10, 15, 20, 30, 60, 120];

/// What a Minecraft server says when `save-all` is done ("Saved the game"; older versions: "Saved the world").
pub fn is_saved(line: &str) -> bool {
    let message = strip_log_prefix(line);
    message.eq_ignore_ascii_case("Saved the game") || message.eq_ignore_ascii_case("Saved the world")
}

/// Decides when the running server is due a backup. Only one server runs at a time, so it follows one id.
#[derive(Debug, Default)]
pub struct BackupClock {
    id: Option<String>,
    last_at: i64,
    /// Somebody played since the last backup. A world nobody was in is not worth another copy.
    dirty: bool,
}

impl BackupClock {
    /// The server came online. `newest` is when its newest existing backup was made.
    pub fn online(&mut self, id: &str, newest: Option<i64>) {
        if self.id.as_deref() != Some(id) {
            self.last_at = 0;
        }
        self.id = Some(id.to_string());
        self.last_at = self.last_at.max(newest.unwrap_or(0));
        self.dirty = true;
    }

    pub fn players(&mut self, count: usize) {
        if count > 0 {
            self.dirty = true;
        }
    }

    pub fn due(&self, id: &str, settings: BackupSettings, has_any: bool, now_ms: i64) -> bool {
        self.id.as_deref() == Some(id) && settings.auto && now_ms - self.last_at >= settings.interval_min * 60_000 && (!has_any || self.dirty)
    }

    /// A clean stop gets one last backup, unless one was just made or nothing changed since the last.
    pub fn wants_stop_backup(&self, id: &str, settings: BackupSettings, has_any: bool, now_ms: i64) -> bool {
        let recent = self.id.as_deref() == Some(id) && now_ms - self.last_at < RECENT_MS;
        let dirty = self.id.as_deref() != Some(id) || self.dirty;
        settings.auto && !recent && (!has_any || dirty)
    }

    /// A backup was made; `players` is how many are on right now (they will change the world again).
    pub fn done(&mut self, id: &str, now_ms: i64, players: usize) {
        if self.id.as_deref() == Some(id) {
            self.last_at = now_ms;
            self.dirty = players > 0;
        }
    }
}

pub fn backup_settings(data: &Path, id: &str) -> BackupSettings {
    profiles::get(data, id).map_or(BackupSettings { auto: false, interval_min: 30, keep: 5 }, |p| backups::backup_settings(&p))
}

pub fn sleep_settings(data: &Path, id: &str) -> SleepSettings {
    profiles::get(data, id).map_or(SleepSettings { auto: false, idle_min: 20 }, |p| voxelport_core::sleep::sleep_settings(&p))
}

/// Saves one part of a server's backup or sleep settings, through the core's own checks.
pub fn save(data: &Path, id: &str, section: &str, change: serde_json::Value) -> Result<(), String> {
    let profile = profiles::get(data, id).ok_or("Server profile not found.")?;
    let merged = match section {
        "backups" => {
            let changes = backups::validate_backup_settings(&change)?;
            let mut s = backups::backup_settings(&profile);
            if let Some(a) = changes.get("auto").and_then(serde_json::Value::as_bool) {
                s.auto = a;
            }
            if let Some(n) = changes.get("intervalMin").and_then(serde_json::Value::as_i64) {
                s.interval_min = n;
            }
            if let Some(n) = changes.get("keep").and_then(serde_json::Value::as_i64) {
                s.keep = n;
            }
            s.to_json()
        }
        _ => {
            let changes = voxelport_core::sleep::validate_sleep_settings(&change)?;
            let mut s = voxelport_core::sleep::sleep_settings(&profile);
            if let Some(a) = changes.get("auto").and_then(serde_json::Value::as_bool) {
                s.auto = a;
            }
            if let Some(n) = changes.get("idleMin").and_then(serde_json::Value::as_i64) {
                s.idle_min = n;
            }
            s.to_json()
        }
    };
    let mut c = serde_json::Map::new();
    c.insert(section.to_string(), merged);
    profiles::update(data, id, &c).map(|_| ())
}

/// A development build can run the clocks faster (`VOXELPORT_SLEEP_SPEED=60`: a minute counts as a second), so
/// trying auto-sleep and backups does not mean waiting for them. Release builds always use 1.
pub fn clock_speed() -> i64 {
    if cfg!(debug_assertions) {
        std::env::var("VOXELPORT_SLEEP_SPEED").ok().and_then(|s| s.parse().ok()).filter(|n| (1..=600).contains(n)).unwrap_or(1)
    } else {
        1
    }
}

/// Backs up a running Java server: saving is held, the world flushed to disk, copied, and saving switched back on,
/// whatever happens. `saved` is told by run.rs when the server prints "Saved the game".
pub async fn live_backup(server: ServerProcess, saved: Arc<Notify>, data: std::path::PathBuf, id: String, reason: &'static str) -> Result<String, String> {
    server.send_command("save-off").await;
    let flushed = saved.notified();
    tokio::pin!(flushed);
    // Listen before asking, so a fast answer is not missed.
    flushed.as_mut().enable();
    server.send_command("save-all flush").await;
    let in_time = tokio::time::timeout(SAVE_WAIT, flushed).await.is_ok();
    let result = tokio::task::spawn_blocking(move || jobs::backup_as(&data, &id, reason)).await.map_err(|e| e.to_string()).and_then(|r| r);
    if server.is_running() {
        server.send_command("save-on").await;
    }
    match result {
        Ok(said) if !in_time => Ok(format!("{said} (the server was slow to save, so it copied what was on disk)")),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: BackupSettings = BackupSettings { auto: true, interval_min: 30, keep: 5 };
    const MIN: i64 = 60_000;

    #[test]
    fn a_backup_is_due_after_the_interval_only_if_someone_played() {
        let mut c = BackupClock::default();
        c.online("a", Some(0));
        assert!(!c.due("a", S, true, 29 * MIN));
        assert!(c.due("a", S, true, 30 * MIN), "coming online counts as changed");
        c.done("a", 30 * MIN, 0);
        assert!(!c.due("a", S, true, 70 * MIN), "nobody played since the last backup");
        c.players(2);
        assert!(c.due("a", S, true, 70 * MIN));
        assert!(!c.due("b", S, true, 70 * MIN), "only the running server");
        assert!(!c.due("a", BackupSettings { auto: false, ..S }, true, 70 * MIN), "off means off");
    }

    #[test]
    fn a_server_with_no_backups_gets_its_first_one_when_due_even_if_nobody_played() {
        let mut c = BackupClock::default();
        c.online("a", None);
        c.done("a", 0, 0);
        assert!(c.due("a", S, false, 31 * MIN));
    }

    #[test]
    fn a_stop_backs_up_unless_one_was_just_made_or_nothing_changed() {
        let mut c = BackupClock::default();
        c.online("a", Some(0));
        assert!(c.wants_stop_backup("a", S, true, 10 * MIN));
        c.done("a", 10 * MIN, 0);
        assert!(!c.wants_stop_backup("a", S, true, 11 * MIN), "just made one");
        assert!(!c.wants_stop_backup("a", S, true, 50 * MIN), "nothing changed since");
        assert!(c.wants_stop_backup("a", S, false, 50 * MIN), "no backups at all yet");
        assert!(!c.wants_stop_backup("a", BackupSettings { auto: false, ..S }, false, 50 * MIN));
    }

    #[test]
    fn the_save_line_is_recognised_behind_the_log_prefix() {
        assert!(is_saved("[12:00:01 INFO]: Saved the game"));
        assert!(is_saved("[12:00:01] [Server thread/INFO]: Saved the world"));
        assert!(!is_saved("[12:00:01 INFO]: <Alex> Saved the game"));
    }

    #[test]
    fn settings_are_saved_through_the_core_checks() {
        let data = tempfile::tempdir().unwrap();
        let p = profiles::create(data.path(), &serde_json::json!({ "name": "a", "type": "paper", "version": "26.3", "serverDir": data.path().to_string_lossy(), "port": 25565, "minRamMb": 1024, "maxRamMb": 2048 })).unwrap();
        let id = p["id"].as_str().unwrap();
        save(data.path(), id, "backups", serde_json::json!({ "intervalMin": 60 })).unwrap();
        save(data.path(), id, "sleep", serde_json::json!({ "auto": false, "idleMin": 10 })).unwrap();
        assert_eq!(backup_settings(data.path(), id), BackupSettings { auto: true, interval_min: 60, keep: 5 });
        assert_eq!(sleep_settings(data.path(), id), SleepSettings { auto: false, idle_min: 10 });
        assert!(save(data.path(), id, "backups", serde_json::json!({ "keep": 999 })).is_err());
    }
}
