pub mod compare_chart;
pub mod export;
pub mod health_edit;
pub mod import;
pub mod process;
pub mod query;
pub mod workspace;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::engine::pool::DbPool;
use crate::security::AuthorizedReadRegistry;
use crate::tasks::TaskRegistry;
use crate::types::RawWorkbook;

pub struct FallbackImportSession {
    pub file_name: String,
    pub file_type: String,
    pub workbook: RawWorkbook,
}

pub struct AppState {
    pub pool: Arc<DbPool>,
    pub tasks: Arc<TaskRegistry>,
    pub fallback_sessions: Arc<Mutex<HashMap<String, FallbackImportSession>>>,
    pub authorized_paths: Arc<AuthorizedReadRegistry>,
}

impl AppState {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self {
            pool,
            tasks: Arc::new(TaskRegistry::new()),
            fallback_sessions: Arc::new(Mutex::new(HashMap::new())),
            authorized_paths: Arc::new(AuthorizedReadRegistry::new()),
        }
    }
}
