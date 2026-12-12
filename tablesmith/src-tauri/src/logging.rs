use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use chrono::Utc;

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024; // 5 MB per file
const MAX_ARCHIVES: usize = 2; // current + .log.1 + .log.2 = 3 files (<= 15 MB total)

struct RingLogger {
    log_path: PathBuf,
}

static LOGGER: OnceLock<Mutex<RingLogger>> = OnceLock::new();

/// Initialize the local ring diagnostic logger under `$APPDATA/com.zhanglx.tablesmith/logs/tablesmith.log`.
/// Never records business cell data or raw unredacted sensitive user paths.
pub fn init_logger(app_data_dir: &std::path::Path) {
    let logs_dir = app_data_dir.join("logs");
    let _ = fs::create_dir_all(&logs_dir);
    let log_path = logs_dir.join("tablesmith.log");
    let _ = LOGGER.set(Mutex::new(RingLogger { log_path }));
    log_event("INFO", "startup", "app_init", "-", 0, 0, "ok");
}

fn rotate_if_needed(log_path: &std::path::Path) {
    let size = fs::metadata(log_path).map(|m| m.len()).unwrap_or(0);
    if size < MAX_LOG_BYTES {
        return;
    }
    let parent = match log_path.parent() {
        Some(p) => p,
        None => return,
    };
    let stem = log_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tablesmith.log");

    for i in (1..=MAX_ARCHIVES).rev() {
        let src = if i == 1 {
            log_path.to_path_buf()
        } else {
            parent.join(format!("{stem}.{}", i - 1))
        };
        let dst = parent.join(format!("{stem}.{i}"));
        if src.exists() {
            let _ = fs::remove_file(&dst);
            let _ = fs::rename(&src, &dst);
        }
    }
}

/// Sanitized structured log entry: accepts only static target/cmd names, task IDs,
/// numeric counters, elapsed milliseconds, and status/error codes — never raw row text.
pub fn log_event(
    level: &'static str,
    target: &'static str,
    cmd: &'static str,
    task_id: &str,
    rows: u64,
    elapsed_ms: u128,
    status: &str,
) {
    let Some(lock) = LOGGER.get() else {
        return;
    };
    let Ok(guard) = lock.lock() else {
        return;
    };
    rotate_if_needed(&guard.log_path);
    let safe_task: String = task_id
        .chars()
        .take(36)
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let safe_status: String = status
        .chars()
        .take(32)
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let line = format!(
        "[{}] [{}] [{}] cmd={} task={} rows={} elapsed_ms={} status={}\n",
        Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        level,
        target,
        cmd,
        if safe_task.is_empty() {
            "-"
        } else {
            &safe_task
        },
        rows,
        elapsed_ms,
        if safe_status.is_empty() {
            "ok"
        } else {
            &safe_status
        },
    );
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&guard.log_path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

pub fn log_cmd_ok(cmd: &'static str, task_id: &str, rows: u64, elapsed_ms: u128) {
    log_event("INFO", "ipc", cmd, task_id, rows, elapsed_ms, "ok");
}

pub fn log_cmd_err(cmd: &'static str, task_id: &str, code: &str, elapsed_ms: u128) {
    log_event("WARN", "ipc", cmd, task_id, 0, elapsed_ms, code);
}
