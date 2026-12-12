use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use duckdb::InterruptHandle;
use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};

const PRE_CANCEL_TTL: Duration = Duration::from_secs(60);

struct TaskEntry {
    token: CancellationToken,
    interrupt: Option<Arc<InterruptHandle>>,
}

struct RegistryInner {
    active: HashMap<String, TaskEntry>,
    cancelled_before_register: HashMap<String, Instant>,
}

/// Thread-safe task cancellation registry with race-free pre-cancellation support
/// (`cancelled_before_register` with 60s TTL) and DuckDB `InterruptHandle` attachment.
#[derive(Clone)]
pub struct TaskRegistry {
    inner: Arc<Mutex<RegistryInner>>,
}

impl Default for TaskRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskRegistry {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RegistryInner {
                active: HashMap::new(),
                cancelled_before_register: HashMap::new(),
            })),
        }
    }

    fn prune_expired(map: &mut HashMap<String, Instant>) {
        let now = Instant::now();
        map.retain(|_, ts| now.saturating_duration_since(*ts) < PRE_CANCEL_TTL);
    }

    /// Register a task before starting work. If `cancel_task(task_id)` already arrived before
    /// registration, immediately returns `Err(AppError::cancelled())`.
    pub fn register(&self, task_id: &str) -> AppResult<TaskGuard> {
        let token = CancellationToken::new();
        if task_id.is_empty() {
            return Ok(TaskGuard {
                registry: self.clone(),
                task_id: String::new(),
                token,
            });
        }
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| AppError::db("任务注册表锁异常"))?;
        Self::prune_expired(&mut guard.cancelled_before_register);
        if guard.cancelled_before_register.remove(task_id).is_some() {
            return Err(AppError::cancelled());
        }
        guard.active.insert(
            task_id.to_string(),
            TaskEntry {
                token: token.clone(),
                interrupt: None,
            },
        );
        Ok(TaskGuard {
            registry: self.clone(),
            task_id: task_id.to_string(),
            token,
        })
    }

    /// Convenience helper combining `register` and optional DuckDB `InterruptHandle` attachment.
    pub fn register_with_interrupt(
        &self,
        task_id: &str,
        handle: Option<Arc<InterruptHandle>>,
    ) -> AppResult<TaskGuard> {
        let guard = self.register(task_id)?;
        if let Some(h) = handle {
            guard.attach_interrupt(h);
        }
        Ok(guard)
    }

    /// Attach a DuckDB connection's `InterruptHandle` to a registered task.
    /// If the task was already cancelled in the meantime, triggers `interrupt()` immediately.
    pub fn attach_interrupt(&self, task_id: &str, handle: Arc<InterruptHandle>) {
        if task_id.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.inner.lock()
            && let Some(entry) = guard.active.get_mut(task_id)
        {
            if entry.token.is_cancelled() {
                handle.interrupt();
            } else {
                entry.interrupt = Some(handle);
            }
        }
    }

    /// Cancel an active task or record a pre-cancellation tombstone if not yet registered.
    /// Always returns `true` for deterministic caller semantics (SDD §3.2 #43).
    pub fn cancel(&self, task_id: &str) -> bool {
        if task_id.is_empty() {
            return false;
        }
        if let Ok(mut guard) = self.inner.lock() {
            Self::prune_expired(&mut guard.cancelled_before_register);
            if let Some(entry) = guard.active.get(task_id) {
                entry.token.cancel();
                if let Some(handle) = &entry.interrupt {
                    handle.interrupt();
                }
                return true;
            }
            guard
                .cancelled_before_register
                .insert(task_id.to_string(), Instant::now());
            return true;
        }
        false
    }

    fn unregister(&self, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.inner.lock() {
            guard.active.remove(task_id);
        }
    }
}

/// RAII guard that automatically unregisters the task when dropped.
pub struct TaskGuard {
    registry: TaskRegistry,
    task_id: String,
    token: CancellationToken,
}

impl TaskGuard {
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    pub fn check_cancelled(&self) -> AppResult<()> {
        if self.token.is_cancelled() {
            Err(AppError::cancelled())
        } else {
            Ok(())
        }
    }

    pub fn attach_interrupt(&self, handle: Arc<InterruptHandle>) {
        self.registry.attach_interrupt(&self.task_id, handle);
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.registry.unregister(&self.task_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_cancel_blocks_registration() {
        let reg = TaskRegistry::new();
        assert!(reg.cancel("t-pre-1"));
        let res = reg.register("t-pre-1");
        assert!(res.is_err());
        assert_eq!(
            res.err().map(|e| e.code),
            Some(crate::error::AppErrorCode::Cancelled)
        );
    }

    #[test]
    fn active_cancel_sets_token() {
        let reg = TaskRegistry::new();
        let guard = reg.register("t-active-1").ok();
        assert!(guard.is_some());
        if let Some(g) = guard {
            assert!(!g.is_cancelled());
            assert!(reg.cancel("t-active-1"));
            assert!(g.is_cancelled());
        }
    }
}
