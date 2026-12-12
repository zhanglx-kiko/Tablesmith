use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Mutex;

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::{AppError, AppResult};

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Compute SHA-256 hex digest of a path string (used so raw user paths never leak into logs or DB).
pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Validate a 32-char lowercase hexadecimal identifier (for dynamic DuckDB table names).
pub fn is_valid_hex_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn new_hex_id() -> String {
    Uuid::new_v4().simple().to_string()
}

/// Check if a path contains `..`, NUL bytes, or UNC network prefix.
pub fn has_unsafe_path_components(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.contains('\0')
        || s.starts_with(r"\\?\UNC\")
        || s.starts_with(r"\\") && !s.starts_with(r"\\?\")
    {
        return true;
    }
    for comp in path.components() {
        match comp {
            Component::ParentDir => return true,
            Component::Prefix(p) => match p.kind() {
                Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) => return true,
                _ => {}
            },
            _ => {}
        }
    }
    false
}

/// Sanitize a single filename (stripping separators, illegal chars, control chars, reserved Windows device names)
/// and ensure the expected extension is present without duplication (e.g., `sales.csv` + `csv` -> `sales.csv`).
pub fn sanitize_filename(raw_name: &str, expected_ext: Option<&str>) -> String {
    let base = raw_name.rsplit(['/', '\\']).next().unwrap_or("export");

    let mut cleaned: String = base
        .chars()
        .filter(|&c| {
            !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && (c as u32) >= 0x20
        })
        .collect();
    cleaned = cleaned.trim().trim_end_matches('.').to_string();
    if cleaned.is_empty() {
        cleaned = "export".to_string();
    }

    // Handle multi-part extension like `.tablesmith-steps.json` or simple extension like `csv`.
    if let Some(ext) = expected_ext {
        let ext_clean = ext.trim_start_matches('.');
        let suffix = format!(".{ext_clean}");
        if !cleaned
            .to_ascii_lowercase()
            .ends_with(&suffix.to_ascii_lowercase())
        {
            cleaned.push_str(&suffix);
        }
    }

    // Guard Windows reserved device names on the stem (before first dot).
    let stem = cleaned.split('.').next().unwrap_or("");
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|r| r.eq_ignore_ascii_case(stem))
    {
        cleaned.insert(0, '_');
    }

    // Keep filename under 200 chars to stay safe across filesystems.
    if cleaned.chars().count() > 200 {
        if let Some(ext) = expected_ext {
            let ext_clean = ext.trim_start_matches('.');
            let suffix = format!(".{ext_clean}");
            let stem_part = cleaned.strip_suffix(&suffix).unwrap_or(&cleaned);
            let truncated: String = stem_part.chars().take(180).collect();
            cleaned = format!("{truncated}{suffix}");
        } else {
            cleaned = cleaned.chars().take(200).collect();
        }
    }

    cleaned
}

/// Canonicalize a path for consistent prefix comparisons across Windows `\\?\` verbatim prefixes.
pub fn canonicalize_existing_dir(dir: &Path) -> AppResult<PathBuf> {
    if has_unsafe_path_components(dir) {
        return Err(AppError::permission_denied(
            "不允许包含上级目录跳转或网络共享路径",
        ));
    }
    let meta = fs::symlink_metadata(dir)
        .map_err(|_| AppError::permission_denied("目标目录不存在或无法访问"))?;
    if !meta.is_dir() && !meta.file_type().is_symlink() {
        return Err(AppError::permission_denied("所选导出路径不是目录"));
    }
    let canon = fs::canonicalize(dir)
        .map_err(|e| AppError::permission_denied(format!("无法解析导出目录真实路径：{e}")))?;
    if !canon.is_dir() {
        return Err(AppError::permission_denied("目标导出路径不是有效目录"));
    }
    Ok(canon)
}

/// Validate an export destination path against the trusted directory allowlist:
/// 1. Rejects empty paths, `..`, UNC shares, and NUL bytes.
/// 2. Immediately rejects if `target_path` itself is an existing OR dangling symlink (`symlink_metadata`).
/// 3. Canonicalizes parent directory (resolving any directory-level symlinks / NTFS junctions)
///    and enforces it is strictly inside one of `allowed_roots`.
/// 4. Sanitizes the filename component and re-checks the resolved path is not a symlink.
pub fn validate_export_target(
    target_path: &str,
    expected_ext: Option<&str>,
    allowed_roots: &[PathBuf],
) -> AppResult<PathBuf> {
    if target_path.trim().is_empty() {
        return Err(AppError::invalid_input("导出文件路径不能为空"));
    }
    let raw = Path::new(target_path);
    if has_unsafe_path_components(raw) {
        return Err(AppError::permission_denied(
            "导出路径包含非法的上级目录或网络共享路径，已安全拦截",
        ));
    }

    // Reject file-level symlink (including dangling symlinks!) before touching anything.
    if let Ok(meta) = fs::symlink_metadata(raw)
        && meta.file_type().is_symlink()
    {
        return Err(AppError::permission_denied(
            "检测到目标文件为符号链接（含悬空链接），已安全拦截导出",
        ));
    }

    let parent = raw
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| AppError::permission_denied("导出路径缺少有效的目标目录"))?;

    let raw_name = raw
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| AppError::invalid_input("导出文件名无效"))?;
    let safe_name = sanitize_filename(raw_name, expected_ext);

    let canon_parent = fs::canonicalize(parent).map_err(|_| {
        AppError::permission_denied("目标导出目录不存在或无权访问，请重新选择导出目录")
    })?;

    if !canon_parent.is_dir() {
        return Err(AppError::permission_denied("目标导出路径的父级不是目录"));
    }

    let mut allowed_canon: Vec<PathBuf> = Vec::new();
    for root in allowed_roots {
        if let Ok(c) = fs::canonicalize(root) {
            allowed_canon.push(c);
        }
    }

    let is_allowed = allowed_canon
        .iter()
        .any(|root| path_starts_with_case_aware(&canon_parent, root));
    if !is_allowed {
        return Err(AppError::permission_denied(
            "目标目录未经授权或通过符号链接越界，请先通过「更改目录」选择合法导出目录",
        ));
    }

    let final_candidate = canon_parent.join(&safe_name);
    if let Ok(meta) = fs::symlink_metadata(&final_candidate)
        && meta.file_type().is_symlink()
    {
        return Err(AppError::permission_denied(
            "检测到目标文件为符号链接（含悬空链接），已安全拦截导出",
        ));
    }

    Ok(final_candidate)
}

fn path_starts_with_case_aware(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let p = path.to_string_lossy().to_ascii_lowercase();
        let r = root.to_string_lossy().to_ascii_lowercase();
        let r_trimmed = r.trim_end_matches(['\\', '/']);
        if p == r_trimmed {
            return true;
        }
        p.starts_with(&format!("{r_trimmed}\\")) || p.starts_with(&format!("{r_trimmed}/"))
    }
    #[cfg(not(windows))]
    {
        path.starts_with(root)
    }
}

/// Resolve a non-colliding file path by appending `(1)`, `(2)`, ... before the extension.
/// Uses `symlink_metadata` so existing files AND dangling symlinks are both skipped safely.
pub fn resolve_unique_path(path: &Path) -> AppResult<PathBuf> {
    if fs::symlink_metadata(path).is_err() {
        return Ok(path.to_path_buf());
    }

    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("export");

    // Preserve compound extension `.tablesmith-steps.json`
    let (file_stem, extension): (&str, Option<&str>) =
        if let Some(stem) = file_name.strip_suffix(".tablesmith-steps.json") {
            (stem, Some("tablesmith-steps.json"))
        } else {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("export");
            let ext = path.extension().and_then(|s| s.to_str());
            (stem, ext)
        };

    // Avoid `name (1) (1).ext`: if stem ends with ` (N)`, increment from N + 1.
    let (base_stem, start_counter) = if let Some(open_paren) = file_stem.rfind(" (") {
        if file_stem.ends_with(')') {
            let num_str = &file_stem[open_paren + 2..file_stem.len() - 1];
            if let Ok(n) = num_str.parse::<usize>() {
                (&file_stem[..open_paren], n.saturating_add(1))
            } else {
                (file_stem, 1)
            }
        } else {
            (file_stem, 1)
        }
    } else {
        (file_stem, 1)
    };

    for offset in 0..10_000usize {
        let counter = start_counter.saturating_add(offset);
        let new_name = match extension {
            Some(ext) => format!("{base_stem} ({counter}).{ext}"),
            None => format!("{base_stem} ({counter})"),
        };
        let candidate = parent.join(new_name);
        if fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }

    Err(AppError::io(
        "当前目录同名文件超过 10,000 个上限，请更换导出文件名或目录",
    ))
}

pub fn strip_win_verbatim_prefix(s: &str) -> String {
    s.strip_prefix(r"\\?\").unwrap_or(s).to_string()
}

pub fn is_path_within_roots(canon_path: &Path, allowed_roots: &[PathBuf]) -> bool {
    let mut allowed_canon: Vec<PathBuf> = Vec::new();
    for root in allowed_roots {
        if let Ok(c) = fs::canonicalize(root) {
            allowed_canon.push(c);
        }
    }
    allowed_canon
        .iter()
        .any(|root| path_starts_with_case_aware(canon_path, root))
}

/// Process-scoped in-memory registry of canonical file paths explicitly chosen by the user
/// via Rust-controlled native file dialogs or OS window drag-drop events (W5).
#[derive(Default)]
pub struct AuthorizedReadRegistry {
    paths: Mutex<HashSet<PathBuf>>,
}

impl AuthorizedReadRegistry {
    pub fn new() -> Self {
        Self {
            paths: Mutex::new(HashSet::new()),
        }
    }

    /// Canonicalize and register a user-selected regular file path (rejecting symlinks and `..`).
    pub fn register_trusted_file(&self, path: &Path) -> AppResult<PathBuf> {
        if has_unsafe_path_components(path) {
            return Err(AppError::permission_denied(
                "不允许登记包含上级目录跳转或网络共享的文件路径",
            ));
        }
        let meta = fs::symlink_metadata(path)
            .map_err(|_| AppError::permission_denied("所选文件不存在或无法访问"))?;
        if meta.file_type().is_symlink() {
            return Err(AppError::permission_denied(
                "检测到符号链接文件，出于安全边界策略已拒绝登记",
            ));
        }
        let canon = fs::canonicalize(path)
            .map_err(|e| AppError::permission_denied(format!("无法解析所选文件真实路径：{e}")))?;
        if !canon.is_file() {
            return Err(AppError::permission_denied("所选路径不是有效常规文件"));
        }
        let mut guard = self
            .paths
            .lock()
            .map_err(|_| AppError::io("读取授权登记表锁异常"))?;
        guard.insert(canon.clone());
        Ok(canon)
    }

    /// Verify that `raw_path` is an authorized readable file in this process session,
    /// or resides strictly inside `TABLESMITH_E2E_GRANT_DIR` when BOTH `TABLESMITH_APP_DATA_DIR`
    /// and `TABLESMITH_E2E_GRANT_DIR` are simultaneously set.
    pub fn verify_read_allowed(&self, raw_path: &Path) -> AppResult<PathBuf> {
        let app_data_env = std::env::var_os("TABLESMITH_APP_DATA_DIR");
        let grant_dir_env = std::env::var_os("TABLESMITH_E2E_GRANT_DIR");
        self.verify_read_allowed_with_env(
            raw_path,
            app_data_env.as_deref(),
            grant_dir_env.as_deref(),
        )
    }

    pub fn verify_read_allowed_with_env(
        &self,
        raw_path: &Path,
        app_data_env: Option<&OsStr>,
        grant_dir_env: Option<&OsStr>,
    ) -> AppResult<PathBuf> {
        if raw_path.as_os_str().is_empty()
            || !raw_path.is_absolute()
            || has_unsafe_path_components(raw_path)
        {
            return Err(AppError::permission_denied(
                "拒绝访问相对路径、上级目录跳转或未经授权的文件路径",
            ));
        }

        let meta = fs::symlink_metadata(raw_path)
            .map_err(|_| AppError::permission_denied("目标文件路径未经授权或不存在"))?;
        if meta.file_type().is_symlink() {
            return Err(AppError::permission_denied(
                "检测到符号链接路径，已安全拦截文件读取",
            ));
        }

        let canon = fs::canonicalize(raw_path)
            .map_err(|_| AppError::permission_denied("无法解析目标文件真实路径，已拒绝读取"))?;
        if !canon.is_file() {
            return Err(AppError::permission_denied(
                "目标路径不是常规文件，已拒绝读取",
            ));
        }

        if !components_match_exact_case(raw_path, &canon) {
            return Err(AppError::permission_denied(
                "文件路径大小写与真实登记路径不一致，已安全拦截",
            ));
        }

        let guard = self
            .paths
            .lock()
            .map_err(|_| AppError::io("读取授权登记表锁异常"))?;
        if guard.contains(&canon) {
            return Ok(canon);
        }
        drop(guard);

        // Dual-env E2E grant hook: active ONLY when BOTH env vars are non-empty.
        if let (Some(app_dir), Some(grant_dir)) = (app_data_env, grant_dir_env)
            && !app_dir.is_empty()
            && !grant_dir.is_empty()
            && let Ok(canon_grant) = fs::canonicalize(Path::new(grant_dir))
            && canon_grant.is_dir()
            && canon != canon_grant
            && canon.starts_with(&canon_grant)
        {
            return Ok(canon);
        }

        Err(AppError::permission_denied(
            "文件路径未经本轮会话用户授权，请通过文件选择框或拖放导入",
        ))
    }
}

fn components_match_exact_case(raw_path: &Path, canon_path: &Path) -> bool {
    if raw_path.file_name() != canon_path.file_name() {
        return false;
    }
    let raw_normals: Vec<&OsStr> = raw_path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    let canon_normals: Vec<&OsStr> = canon_path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    if raw_normals.len() != canon_normals.len() {
        return false;
    }
    for (r, c) in raw_normals.iter().zip(canon_normals.iter()) {
        // Allow Windows 8.3 short-name segments (containing `~`) in system TEMP roots,
        // while requiring exact case-sensitive match on every regular segment.
        if r != c && !r.to_string_lossy().contains('~') {
            return false;
        }
    }
    true
}

/// Atomically write to a unique non-colliding path via a same-directory `.tablesmith.<uuid>.tmp` file,
/// calling `sync_all()` before rename and cleaning up the temp file on any error.
pub fn atomic_write_to_unique_path<F>(
    validated_target: &Path,
    writer: F,
) -> AppResult<(PathBuf, u64)>
where
    F: FnOnce(&mut File) -> AppResult<()>,
{
    let final_path = resolve_unique_path(validated_target)?;
    let parent = final_path
        .parent()
        .ok_or_else(|| AppError::io("无法确定目标目录"))?;
    let tmp_name = format!(".tablesmith.{}.tmp", new_hex_id());
    let tmp_path = parent.join(tmp_name);

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;

    let write_res = (|| -> AppResult<u64> {
        writer(&mut file)?;
        file.flush()?;
        file.sync_all()?;
        let len = file.metadata()?.len();
        Ok(len)
    })();

    drop(file);

    let bytes_written = match write_res {
        Ok(len) => len,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    // Re-check right before rename to defend against TOCTOU symlink injection.
    let target_final = if let Ok(meta) = fs::symlink_metadata(&final_path) {
        if meta.file_type().is_symlink() {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppError::permission_denied(
                "落盘前检测到目标路径变为符号链接，已中止写入",
            ));
        }
        resolve_unique_path(&final_path)?
    } else {
        final_path
    };

    if let Err(err) = fs::rename(&tmp_path, &target_final) {
        let _ = fs::remove_file(&tmp_path);
        return Err(AppError::from(err));
    }

    Ok((target_final, bytes_written))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_filenames_and_dedups_extension() {
        assert_eq!(sanitize_filename("sales.csv", Some("csv")), "sales.csv");
        assert_eq!(sanitize_filename("sales", Some("csv")), "sales.csv");
        assert_eq!(
            sanitize_filename("a/b\\c:d*e?.csv", Some("csv")),
            "c_de.csv".replace('_', "")
        );
        assert_eq!(sanitize_filename("CON.csv", Some("csv")), "_CON.csv");
        assert_eq!(
            sanitize_filename("my.tablesmith-steps.json", Some("tablesmith-steps.json")),
            "my.tablesmith-steps.json"
        );
    }

    #[test]
    fn resolves_unique_paths_without_double_parens() {
        let dir = std::env::temp_dir().join(format!("ts-sec-{}", new_hex_id()));
        fs::create_dir_all(&dir).ok();
        let p = dir.join("report.xlsx");
        assert_eq!(resolve_unique_path(&p).ok(), Some(p.clone()));
        fs::write(&p, b"1").ok();
        let p1 = dir.join("report (1).xlsx");
        assert_eq!(resolve_unique_path(&p).ok(), Some(p1.clone()));
        fs::write(&p1, b"2").ok();
        let p2 = dir.join("report (2).xlsx");
        assert_eq!(resolve_unique_path(&p1).ok(), Some(p2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_parent_traversal_and_unauthorized_dir() {
        let allowed = std::env::temp_dir().join(format!("ts-allow-{}", new_hex_id()));
        let outside = std::env::temp_dir().join(format!("ts-out-{}", new_hex_id()));
        fs::create_dir_all(&allowed).ok();
        fs::create_dir_all(&outside).ok();

        let bad_traversal = allowed.join("../escape.csv");
        assert_eq!(
            validate_export_target(
                &bad_traversal.to_string_lossy(),
                Some("csv"),
                std::slice::from_ref(&allowed)
            )
            .err()
            .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );

        let bad_outside = outside.join("file.csv");
        assert_eq!(
            validate_export_target(
                &bad_outside.to_string_lossy(),
                Some("csv"),
                std::slice::from_ref(&allowed)
            )
            .err()
            .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );

        let good = allowed.join("ok.csv");
        assert!(
            validate_export_target(
                &good.to_string_lossy(),
                Some("csv"),
                std::slice::from_ref(&allowed)
            )
            .is_ok()
        );

        let _ = fs::remove_dir_all(&allowed);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn authorized_registry_blocks_unregistered_relative_case_and_symlink_bypasses() {
        let base = std::env::temp_dir().join(format!("ts-auth-{}", new_hex_id()));
        let sub = base.join("SubDir");
        fs::create_dir_all(&sub).expect("create subdir");
        let trusted_file = sub.join("SalesData.csv");
        let secret_file = sub.join("Secret.csv");
        fs::write(&trusted_file, b"a,b\n1,2\n").expect("write trusted");
        fs::write(&secret_file, b"secret,val\n1,2\n").expect("write secret");

        let canon_trusted = fs::canonicalize(&trusted_file).expect("canon trusted");
        let exact_trusted =
            PathBuf::from(strip_win_verbatim_prefix(&canon_trusted.to_string_lossy()));
        let canon_secret = fs::canonicalize(&secret_file).expect("canon secret");
        let exact_secret =
            PathBuf::from(strip_win_verbatim_prefix(&canon_secret.to_string_lossy()));

        let registry = AuthorizedReadRegistry::new();

        // 1. Unregistered path rejected
        let err_unreg = registry.verify_read_allowed_with_env(&exact_trusted, None, None);
        assert_eq!(
            err_unreg.err().map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );

        // 2. Registered path allowed
        registry
            .register_trusted_file(&exact_trusted)
            .expect("register trusted");
        assert!(
            registry
                .verify_read_allowed_with_env(&exact_trusted, None, None)
                .is_ok()
        );
        // Unregistered sibling still rejected
        assert_eq!(
            registry
                .verify_read_allowed_with_env(&exact_secret, None, None)
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );

        // 3. Relative path & `..` parent traversal bypass rejected even when pointing to registered file
        assert_eq!(
            registry
                .verify_read_allowed_with_env(Path::new("SalesData.csv"), None, None)
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );
        let traversal_to_trusted = exact_trusted
            .parent()
            .expect("parent")
            .join("..")
            .join("SubDir")
            .join("SalesData.csv");
        assert_eq!(
            registry
                .verify_read_allowed_with_env(&traversal_to_trusted, None, None)
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );

        // 4. Case-tampered filename and directory rejected
        let wrong_file_case = exact_trusted
            .parent()
            .expect("parent")
            .join("salesdata.csv");
        assert_eq!(
            registry
                .verify_read_allowed_with_env(&wrong_file_case, None, None)
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );
        let wrong_dir_case = exact_trusted
            .parent()
            .and_then(|p| p.parent())
            .expect("grandparent")
            .join("subdir")
            .join("SalesData.csv");
        assert_eq!(
            registry
                .verify_read_allowed_with_env(&wrong_dir_case, None, None)
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );

        // 5. Symlink bypass (if OS privileges allow creating symlink; on Windows non-admin without
        //    Developer Mode symlink_file may return EPERM, so test both when creatable and junction/symlink metadata)
        let link_path = sub.join("LinkToTrusted.csv");
        #[cfg(windows)]
        let symlink_created =
            std::os::windows::fs::symlink_file(&exact_trusted, &link_path).is_ok();
        #[cfg(unix)]
        let symlink_created = std::os::unix::fs::symlink(&exact_trusted, &link_path).is_ok();
        if symlink_created {
            assert_eq!(
                registry
                    .verify_read_allowed_with_env(&link_path, None, None)
                    .err()
                    .map(|e| e.code),
                Some(crate::error::AppErrorCode::PermissionDenied)
            );
            assert_eq!(
                registry
                    .register_trusted_file(&link_path)
                    .err()
                    .map(|e| e.code),
                Some(crate::error::AppErrorCode::PermissionDenied)
            );
        }

        // 6. Dual-env E2E grant hook: single env var alone MUST NOT take effect
        let app_dir = base.join("appdata");
        let grant_dir = base.join("grant");
        fs::create_dir_all(&app_dir).expect("appdata");
        fs::create_dir_all(&grant_dir).expect("grant");
        let granted_raw = grant_dir.join("Fixture.csv");
        fs::write(&granted_raw, b"k,v\n1,2\n").expect("write fixture");
        let canon_granted = fs::canonicalize(&granted_raw).expect("canon granted");
        let exact_granted =
            PathBuf::from(strip_win_verbatim_prefix(&canon_granted.to_string_lossy()));

        // NTFS directory junction inside grant_dir pointing outside grant_dir must also be blocked!
        #[cfg(windows)]
        {
            let junction_dir = grant_dir.join("EscapeJunction");
            let status = std::process::Command::new("cmd.exe")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junction_dir.to_string_lossy(),
                    &sub.to_string_lossy(),
                ])
                .output();
            if status.is_ok_and(|o| o.status.success()) {
                let escaped_file = PathBuf::from(strip_win_verbatim_prefix(
                    &fs::canonicalize(&grant_dir)
                        .expect("canon grant")
                        .join("EscapeJunction")
                        .join("Secret.csv")
                        .to_string_lossy(),
                ));
                assert_eq!(
                    registry
                        .verify_read_allowed_with_env(
                            &escaped_file,
                            Some(app_dir.as_os_str()),
                            Some(grant_dir.as_os_str()),
                        )
                        .err()
                        .map(|e| e.code),
                    Some(crate::error::AppErrorCode::PermissionDenied)
                );
                let _ = fs::remove_dir(&junction_dir);
            }
        }

        // Only TABLESMITH_APP_DATA_DIR set -> rejected
        assert_eq!(
            registry
                .verify_read_allowed_with_env(&exact_granted, Some(app_dir.as_os_str()), None)
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );
        // Only TABLESMITH_E2E_GRANT_DIR set -> rejected
        assert_eq!(
            registry
                .verify_read_allowed_with_env(&exact_granted, None, Some(grant_dir.as_os_str()))
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );
        // Empty string in one of the two -> rejected
        assert_eq!(
            registry
                .verify_read_allowed_with_env(
                    &exact_granted,
                    Some(OsStr::new("")),
                    Some(grant_dir.as_os_str()),
                )
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );
        // Both set -> file inside grant_dir allowed, file outside grant_dir still rejected
        assert!(
            registry
                .verify_read_allowed_with_env(
                    &exact_granted,
                    Some(app_dir.as_os_str()),
                    Some(grant_dir.as_os_str()),
                )
                .is_ok()
        );
        assert_eq!(
            registry
                .verify_read_allowed_with_env(
                    &exact_secret,
                    Some(app_dir.as_os_str()),
                    Some(grant_dir.as_os_str()),
                )
                .err()
                .map(|e| e.code),
            Some(crate::error::AppErrorCode::PermissionDenied)
        );

        let _ = fs::remove_dir_all(&base);
    }
}
