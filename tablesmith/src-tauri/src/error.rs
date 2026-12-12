use serde::Serialize;
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppErrorCode {
    InvalidInput,
    FileTooLarge,
    EncryptedFile,
    MaliciousContent,
    ExpressionError,
    MissingColumn,
    Cancelled,
    FileLocked,
    PermissionDenied,
    IoError,
    DbError,
}

impl AppErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidInput => "INVALID_INPUT",
            Self::FileTooLarge => "FILE_TOO_LARGE",
            Self::EncryptedFile => "ENCRYPTED_FILE",
            Self::MaliciousContent => "MALICIOUS_CONTENT",
            Self::ExpressionError => "EXPRESSION_ERROR",
            Self::MissingColumn => "MISSING_COLUMN",
            Self::Cancelled => "CANCELLED",
            Self::FileLocked => "FILE_LOCKED",
            Self::PermissionDenied => "PERMISSION_DENIED",
            Self::IoError => "IO_ERROR",
            Self::DbError => "DB_ERROR",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppErrorPayload {
    pub code: AppErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

#[derive(Debug, Error)]
#[error("[{code:?}] {message}")]
pub struct AppError {
    pub code: AppErrorCode,
    pub message: String,
    pub detail: Option<Value>,
}

impl AppError {
    pub fn new(code: AppErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    pub fn with_detail(code: AppErrorCode, message: impl Into<String>, detail: Value) -> Self {
        Self {
            code,
            message: message.into(),
            detail: Some(detail),
        }
    }

    pub fn invalid_input(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::InvalidInput, msg)
    }

    pub fn file_too_large(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::FileTooLarge, msg)
    }

    pub fn encrypted_file(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::EncryptedFile, msg)
    }

    pub fn malicious(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::MaliciousContent, msg)
    }

    pub fn expression_error(msg: impl Into<String>, detail: Option<Value>) -> Self {
        Self {
            code: AppErrorCode::ExpressionError,
            message: msg.into(),
            detail,
        }
    }

    pub fn missing_column(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::MissingColumn, msg)
    }

    pub fn cancelled() -> Self {
        Self::new(AppErrorCode::Cancelled, "任务已取消")
    }

    pub fn file_locked(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::FileLocked, msg)
    }

    pub fn permission_denied(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::PermissionDenied, msg)
    }

    pub fn io(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::IoError, msg)
    }

    pub fn db(msg: impl Into<String>) -> Self {
        Self::new(AppErrorCode::DbError, msg)
    }

    pub fn to_payload(&self) -> AppErrorPayload {
        AppErrorPayload {
            code: self.code,
            message: self.message.clone(),
            detail: self.detail.clone(),
        }
    }
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        self.to_payload().serialize(serializer)
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        match err.kind() {
            std::io::ErrorKind::PermissionDenied => {
                Self::permission_denied(format!("无权访问目标文件或目录：{err}"))
            }
            _ => {
                #[cfg(windows)]
                {
                    // ERROR_SHARING_VIOLATION (32) / ERROR_LOCK_VIOLATION (33)
                    if matches!(err.raw_os_error(), Some(32 | 33)) {
                        return Self::file_locked(
                            "文件正被其他程序排他锁定，请先关闭占用程序后重试",
                        );
                    }
                }
                Self::io(format!("文件系统读写异常：{err}"))
            }
        }
    }
}

impl From<duckdb::Error> for AppError {
    fn from(err: duckdb::Error) -> Self {
        let msg = err.to_string();
        if msg.contains("INTERRUPT") || msg.contains("Interrupted") {
            return Self::cancelled();
        }
        Self::db(format!("本地存储引擎操作失败：{msg}"))
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        Self::invalid_input(format!("JSON 序列化/解析失败：{err}"))
    }
}

impl From<AppError> for AppErrorPayload {
    fn from(err: AppError) -> Self {
        err.to_payload()
    }
}

pub type AppResult<T> = Result<T, AppError>;
