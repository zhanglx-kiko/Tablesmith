use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf, Prefix};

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
    if s.contains('\0') || s.starts_with(r"\\?\UNC\") || s.starts_with(r"\\") && !s.starts_with(r"\\?\") {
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
    let base = raw_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("export");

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
        if !cleaned.to_ascii_lowercase().ends_with(&suffix.to_ascii_lowercase()) {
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
            let stem_part = cleaned
                .strip_suffix(&suffix)
                .unwrap_or(&cleaned);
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
        return Err(AppError::permission_denied("不允许包含上级目录跳转或网络共享路径"));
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
    if let Ok(meta) = fs::symlink_metadata(raw) {
        if meta.file_type().is_symlink() {
            return Err(AppError::permission_denied(
                "检测到目标文件为符号链接（含悬空链接），已安全拦截导出",
            ));
        }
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
    if let Ok(meta) = fs::symlink_metadata(&final_candidate) {
        if meta.file_type().is_symlink() {
            return Err(AppError::permission_denied(
                "检测到目标文件为符号链接（含悬空链接），已安全拦截导出",
            ));
        }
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

    Err(AppError::io("当前目录同名文件超过 10,000 个上限，请更换导出文件名或目录"))
}

/// Atomically write to a unique non-colliding path via a same-directory `.tablesmith.<uuid>.tmp` file,
/// calling `sync_all()` before rename and cleaning up the temp file on any error.
pub fn atomic_write_to_unique_path<F>(validated_target: &Path, writer: F) -> AppResult<(PathBuf, u64)>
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
        assert_eq!(sanitize_filename("a/b\\c:d*e?.csv", Some("csv")), "c_de.csv".replace('_', ""));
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
        assert!(validate_export_target(&good.to_string_lossy(), Some("csv"), std::slice::from_ref(&allowed)).is_ok());

        let _ = fs::remove_dir_all(&allowed);
        let _ = fs::remove_dir_all(&outside);
    }
}
