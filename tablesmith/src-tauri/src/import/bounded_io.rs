use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use zip::ZipArchive;

use crate::error::{AppError, AppResult};

pub const MAX_IMPORT_BYTES: u64 = 200 * 1024 * 1024; // 200 MB
pub const MAX_CLIPBOARD_BYTES: usize = 20 * 1024 * 1024; // 20 MB
pub const MAX_ZIP_TOTAL_BYTES: u64 = 1024 * 1024 * 1024; // 1 GB
pub const MAX_ZIP_ENTRY_BYTES: u64 = 512 * 1024 * 1024; // 512 MB

pub const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
pub const ZIP_MAGIC: [u8; 4] = [0x50, 0x4B, 0x03, 0x04];

/// Open a file in shared read-only mode so files currently open in desktop Excel on Windows
/// can still be imported without sharing violation errors (SRS §5.1.5).
pub fn open_shared_readonly(path: &Path) -> AppResult<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ (1) | FILE_SHARE_WRITE (2) | FILE_SHARE_DELETE (4)
        opts.share_mode(0x0000_0001 | 0x0000_0002 | 0x0000_0004);
    }
    let file = opts.open(path)?;
    Ok(file)
}

/// Validate input file existence, regular file type, non-empty size, and `<= 200 MB` cap.
pub fn validate_import_file(path: &Path) -> AppResult<u64> {
    let meta = fs::metadata(path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            AppError::invalid_input("找不到指定的文件，请确认文件未被移动或删除")
        } else {
            AppError::from(e)
        }
    })?;
    if !meta.is_file() {
        return Err(AppError::invalid_input("所选路径不是有效文件"));
    }
    let len = meta.len();
    if len == 0 {
        return Err(AppError::invalid_input("文件内容为空，未检测到有效数据行"));
    }
    if len > MAX_IMPORT_BYTES {
        return Err(AppError::file_too_large(
            "文件大小超过 200 MB 上限，请拆分文件后导入",
        ));
    }
    Ok(len)
}

/// Stream wrapper enforcing per-entry (`512 MB`) and archive-wide (`1 GB`) decompressed byte caps
/// to defeat ZIP bombs before full memory allocation.
pub struct BoundedZipReader<R> {
    inner: R,
    entry_bytes: u64,
    entry_limit: u64,
    total_bytes: Arc<AtomicU64>,
    total_limit: u64,
}

impl<R: Read> BoundedZipReader<R> {
    pub fn new(inner: R, total_bytes: Arc<AtomicU64>) -> Self {
        Self {
            inner,
            entry_bytes: 0,
            entry_limit: MAX_ZIP_ENTRY_BYTES,
            total_bytes,
            total_limit: MAX_ZIP_TOTAL_BYTES,
        }
    }

    pub fn with_limits(
        inner: R,
        total_bytes: Arc<AtomicU64>,
        entry_limit: u64,
        total_limit: u64,
    ) -> Self {
        Self {
            inner,
            entry_bytes: 0,
            entry_limit,
            total_bytes,
            total_limit,
        }
    }
}

impl<R: Read> Read for BoundedZipReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 {
            return Ok(0);
        }
        let n64 = n as u64;
        self.entry_bytes = self.entry_bytes.saturating_add(n64);
        let new_total = self.total_bytes.fetch_add(n64, Ordering::Relaxed).saturating_add(n64);
        if self.entry_bytes > self.entry_limit || new_total > self.total_limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP_BOMB_LIMIT_EXCEEDED",
            ));
        }
        Ok(n)
    }
}

pub fn read_bounded_to_vec<R: Read>(
    reader: R,
    total_bytes: Arc<AtomicU64>,
) -> AppResult<Vec<u8>> {
    let mut bounded = BoundedZipReader::new(reader, total_bytes);
    let mut out = Vec::new();
    match bounded.read_to_end(&mut out) {
        Ok(_) => Ok(out),
        Err(e) if e.to_string().contains("ZIP_BOMB_LIMIT_EXCEEDED") => Err(AppError::malicious(
            "压缩表格解压体积异常膨胀，已安全拦截",
        )),
        Err(e) => Err(AppError::from(e)),
    }
}

pub fn read_bounded_to_string<R: Read>(
    reader: R,
    total_bytes: Arc<AtomicU64>,
) -> AppResult<String> {
    let bytes = read_bounded_to_vec(reader, total_bytes)?;
    String::from_utf8(bytes).map_err(|_| AppError::invalid_input("压缩表格内部 XML 编码损坏"))
}

/// Preflight a ZIP-based spreadsheet (`.xlsx`, `.xlsm`, `.xlsb`, `.ods`) before handing it to
/// `calamine` or returning raw bytes via `read_file_bytes`:
/// - Detects ZIP password encryption (`EncryptedFile`)
/// - Checks declared uncompressed sizes AND streams every entry through `BoundedZipReader`
///   to catch falsified headers / ZIP bombs (`<= 512 MB` per entry, `<= 1 GB` total).
pub fn preflight_zip_file(path: &Path) -> AppResult<()> {
    let file = open_shared_readonly(path)?;
    preflight_zip_reader(file)
}

pub fn preflight_zip_reader<R: Read + io::Seek>(reader: R) -> AppResult<()> {
    let mut archive = ZipArchive::new(reader).map_err(|e| {
        let msg = e.to_string().to_lowercase();
        if msg.contains("password") || msg.contains("encrypt") {
            AppError::encrypted_file(
                "该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入",
            )
        } else {
            AppError::invalid_input(format!("无法读取压缩表格容器：{e}"))
        }
    })?;

    let total_counter = Arc::new(AtomicU64::new(0));
    let mut declared_total: u64 = 0;
    let mut scratch = [0u8; 32 * 1024];

    for i in 0..archive.len() {
        let entry = match archive.by_index(i) {
            Ok(f) => f,
            Err(zip::result::ZipError::UnsupportedArchive(msg))
                if msg.to_lowercase().contains("password")
                    || msg.to_lowercase().contains("encrypt") =>
            {
                return Err(AppError::encrypted_file(
                    "该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入",
                ));
            }
            Err(e) => {
                return Err(AppError::invalid_input(format!(
                    "压缩表格内部条目损坏：{e}"
                )));
            }
        };

        if entry.encrypted() {
            return Err(AppError::encrypted_file(
                "该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入",
            ));
        }

        let entry_declared = entry.size();
        declared_total = declared_total.saturating_add(entry_declared);
        if entry_declared > MAX_ZIP_ENTRY_BYTES || declared_total > MAX_ZIP_TOTAL_BYTES {
            return Err(AppError::malicious(
                "压缩表格解压体积异常膨胀，已安全拦截",
            ));
        }

        // Stream-verify actual decompressed size (defeats forged ZIP central directory sizes)
        let mut bounded = BoundedZipReader::new(entry, Arc::clone(&total_counter));
        loop {
            match bounded.read(&mut scratch) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.to_string().contains("ZIP_BOMB_LIMIT_EXCEEDED") => {
                    return Err(AppError::malicious(
                        "压缩表格解压体积异常膨胀，已安全拦截",
                    ));
                }
                Err(e) => {
                    return Err(AppError::invalid_input(format!(
                        "解压表格流失败：{e}"
                    )));
                }
            }
        }
    }

    Ok(())
}

/// Detect OLE2 encrypted Office containers (`EncryptedPackage` / `EncryptionInfo` or BIFF8 FILEPASS `0x002F`).
pub fn check_ole2_encryption(path: &Path, ext: &str) -> AppResult<()> {
    let file = open_shared_readonly(path)?;
    let Ok(mut comp) = cfb::CompoundFile::open(file) else {
        if ext != "xls" {
            return Err(AppError::encrypted_file(
                "该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入",
            ));
        }
        return Ok(());
    };
    if comp.exists("/EncryptedPackage") || comp.exists("EncryptedPackage")
        || comp.exists("/EncryptionInfo") || comp.exists("EncryptionInfo")
    {
        return Err(AppError::encrypted_file(
            "该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入",
        ));
    }
    if ext != "xls" {
        // An OLE2 file with `.xlsx`/`.xlsm`/`.xlsb` extension is an encrypted OOXML container.
        return Err(AppError::encrypted_file(
            "该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入",
        ));
    }
    // Check BIFF8 FILEPASS record (0x002F) inside Workbook / Book stream
    for stream_name in ["Workbook", "Book"] {
        if let Ok(mut s) = comp.open_stream(stream_name) {
            let mut head = vec![0u8; 4096];
            if let Ok(n) = s.read(&mut head) {
                let mut pos = 0usize;
                while pos + 4 <= n {
                    let typ = u16::from_le_bytes([head[pos], head[pos + 1]]);
                    let len = u16::from_le_bytes([head[pos + 2], head[pos + 3]]) as usize;
                    if typ == 0x002F {
                        return Err(AppError::encrypted_file(
                            "该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入",
                        ));
                    }
                    if typ == 0x000A {
                        break;
                    }
                    pos = pos.saturating_add(4).saturating_add(len);
                }
            }
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn bounded_reader_blocks_expansion_bomb() {
        let zeros = vec![0u8; 4096];
        let total = Arc::new(AtomicU64::new(0));
        let mut reader = BoundedZipReader::with_limits(Cursor::new(zeros), total, 1024, 2048);
        let mut buf = [0u8; 2048];
        let err = reader.read(&mut buf);
        assert!(err.is_err());
    }
}
