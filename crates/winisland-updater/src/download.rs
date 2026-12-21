// Modified by MOSS-dev-code, 2026-12;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::crypto::sha256_file;
use crate::failure::Failure;
use crate::fsutil;
use crate::manifest::Manifest;
use crate::net::Net;
use crate::win32;

const READ_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct WorkPaths {
    pub dir: PathBuf,
    pub part: PathBuf,
    pub archive: PathBuf,
    pub meta: PathBuf,
    pub staging: PathBuf,
}

/// All download and staging state lives under the per-user temp directory and
/// never inside the installation or state directories.
pub fn work_root() -> PathBuf {
    std::env::temp_dir().join("WinIslandUpdater")
}

pub fn work_paths(archive_sha256_hex: &str) -> WorkPaths {
    let root = work_root();
    let dir = root.join(archive_sha256_hex);
    WorkPaths {
        part: dir.join("archive.zip.part"),
        archive: dir.join("archive.zip"),
        meta: dir.join("archive.zip.meta.json"),
        staging: dir.join("staging"),
        dir,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PartMeta {
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    last_modified: Option<String>,
    #[serde(default)]
    total: Option<u64>,
}

impl PartMeta {
    fn validator(&self) -> Option<&str> {
        self.etag
            .as_deref()
            .filter(|tag| !tag.is_empty() && !tag.starts_with("W/"))
            .or(self
                .last_modified
                .as_deref()
                .filter(|value| !value.is_empty()))
    }
}

fn capture_meta(response: &ureq::Response, expected_total: u64) -> PartMeta {
    let etag = response
        .header("ETag")
        .map(str::trim)
        .filter(|tag| !tag.is_empty() && !tag.starts_with("W/"))
        .map(str::to_owned);
    let last_modified = response
        .header("Last-Modified")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    PartMeta {
        etag,
        last_modified,
        total: Some(expected_total),
    }
}

fn read_meta(path: &std::path::Path) -> Option<PartMeta> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn content_length(response: &ureq::Response) -> Option<u64> {
    response
        .header("Content-Length")
        .and_then(|value| value.trim().parse::<u64>().ok())
}

fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let value = value.trim();
    let prefix = value.get(..6)?;
    if !prefix.eq_ignore_ascii_case("bytes ") {
        return None;
    }
    let (range, total) = value[6..].split_once('/')?;
    let total = total.trim().parse::<u64>().ok()?;
    let (start, end) = range.trim().split_once('-')?;
    let start = start.trim().parse::<u64>().ok()?;
    let end = end.trim().parse::<u64>().ok()?;
    if start > end || end >= total {
        return None;
    }
    Some((start, end, total))
}

fn reset_partial(paths: &WorkPaths) {
    let _ = fsutil::remove_file_if_exists(&paths.part);
    let _ = fsutil::remove_file_if_exists(&paths.meta);
    let _ = fsutil::remove_file_if_exists(&paths.archive);
}

fn finalize(paths: &WorkPaths) -> Result<(), Failure> {
    win32::move_file_replace(&paths.part, &paths.archive)
        .map_err(|_| Failure::new("download_storage_failed", "无法保存更新包临时文件"))?;
    let _ = fsutil::remove_file_if_exists(&paths.meta);
    Ok(())
}

/// Streams the response body into `file` starting at `start`, hashing and
/// bounding the write. Bytes already written stay on disk if the transfer fails,
/// which is exactly what a later Range request resumes from.
fn stream_into(
    file: &mut std::fs::File,
    response: ureq::Response,
    start: u64,
    expected_total: u64,
) -> Result<u64, Failure> {
    let mut reader = response.into_reader();
    let mut written = start;
    let mut buffer = [0u8; READ_CHUNK];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(written),
            Ok(count) => {
                let count = count as u64;
                if written.saturating_add(count) > expected_total {
                    return Err(Failure::new(
                        "archive_size_mismatch",
                        "更新包大小与清单不一致",
                    ));
                }
                file.write_all(&buffer[..count as usize]).map_err(|_| {
                    Failure::new("download_storage_failed", "无法写入更新包临时文件")
                })?;
                written += count;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Failure::new("download_interrupted", "更新包下载中断")),
        }
    }
}

/// Makes sure a fully verified archive exists at `paths.archive`. Reuses an
/// already verified archive, resumes a `.part` with HTTP Range when validators
/// allow it, and otherwise safely rewrites from zero.
pub fn ensure_verified_archive(
    net: &Net,
    manifest: &Manifest,
    paths: &WorkPaths,
) -> Result<(), Failure> {
    let spec = &manifest.archive;
    let storage = Failure::new("download_storage_failed", "无法准备更新包临时目录");
    fs::create_dir_all(&paths.dir).map_err(|_| storage)?;

    // A verified archive from an earlier attempt or a killed process is reused.
    if paths.archive.is_file() {
        let complete = fs::symlink_metadata(&paths.archive)
            .map(|meta| meta.file_type().is_file() && meta.len() == spec.size)
            .unwrap_or(false);
        if complete && sha256_file(&paths.archive).ok() == Some(spec.sha256) {
            let _ = fsutil::remove_file_if_exists(&paths.meta);
            let _ = fsutil::remove_file_if_exists(&paths.part);
            return Ok(());
        }
        let _ = fs::remove_file(&paths.archive);
    }

    let mut offset = fsutil::file_len(&paths.part).unwrap_or(0);
    if offset > spec.size {
        reset_partial(paths);
        offset = 0;
    }
    if offset == spec.size {
        if sha256_file(&paths.part).ok() == Some(spec.sha256) {
            finalize(paths)?;
            return Ok(());
        }
        // A complete payload with the wrong hash is unusable; never resume from it.
        reset_partial(paths);
        offset = 0;
    }

    loop {
        let mut stored_etag: Option<String> = None;
        let mut range_header: Option<String> = None;
        let mut if_range_header: Option<String> = None;
        if offset > 0 {
            let Some(meta) = read_meta(&paths.meta) else {
                // Without recorded validators a partial file cannot be resumed safely.
                reset_partial(paths);
                offset = 0;
                continue;
            };
            let usable = meta.total == Some(spec.size) && meta.validator().is_some();
            let Some(validator) = meta.validator().filter(|_| usable).map(str::to_owned) else {
                reset_partial(paths);
                offset = 0;
                continue;
            };
            range_header = Some(format!("bytes={offset}-"));
            if_range_header = Some(validator);
            stored_etag = meta.etag;
        }
        let mut headers: Vec<(&str, &str)> = Vec::with_capacity(2);
        if let Some(range) = range_header.as_deref() {
            headers.push(("Range", range));
        }
        if let Some(validator) = if_range_header.as_deref() {
            headers.push(("If-Range", validator));
        }
        let response = net.get(true, &spec.url, &headers)?;
        let status = response.status();

        if status == 206 && offset > 0 {
            let Some(content_range) = response.header("Content-Range") else {
                reset_partial(paths);
                return Err(Failure::new("range_invalid", "更新包续传响应无效"));
            };
            let Some((start, end, total)) = parse_content_range(content_range) else {
                reset_partial(paths);
                return Err(Failure::new("range_invalid", "更新包续传响应无效"));
            };
            if start != offset || total != spec.size || end + 1 != total {
                reset_partial(paths);
                return Err(Failure::new("range_invalid", "更新包续传响应无效"));
            }
            if let Some(length) = content_length(&response)
                && length != total - start
            {
                reset_partial(paths);
                return Err(Failure::new("range_invalid", "更新包续传响应无效"));
            }
            if let (Some(stored), Some(received)) =
                (stored_etag.as_deref(), response.header("ETag"))
                && received.trim() != stored
            {
                reset_partial(paths);
                return Err(Failure::new(
                    "range_validator_changed",
                    "更新包在下载期间发生变化",
                ));
            }
            let opened = OpenOptions::new()
                .write(true)
                .open(&paths.part)
                .map_err(|_| Failure::new("download_storage_failed", "无法写入更新包临时文件"));
            let wrapped = match opened {
                Ok(mut file) => {
                    if file.seek(SeekFrom::Start(offset)).is_err() {
                        Err(Failure::new(
                            "download_storage_failed",
                            "无法写入更新包临时文件",
                        ))
                    } else {
                        stream_into(&mut file, response, offset, spec.size)
                    }
                }
                Err(failure) => Err(failure),
            };
            match wrapped {
                Ok(written) => {
                    if written != total {
                        // The announced range ended early; the bytes so far stay for another Range request.
                        return Err(Failure::new("download_interrupted", "更新包下载中断"));
                    }
                }
                Err(failure) => {
                    if failure.code == "archive_size_mismatch" {
                        reset_partial(paths);
                    }
                    return Err(failure);
                }
            }
        } else if status == 200 {
            // The server ignored Range or rejected If-Range. Rewriting from zero is
            // the only safe interpretation; appending to the old bytes never happens.
            if let Some(length) = content_length(&response)
                && length != spec.size
            {
                reset_partial(paths);
                return Err(Failure::new(
                    "archive_size_mismatch",
                    "更新包大小与清单不一致",
                ));
            }
            let meta = capture_meta(&response, spec.size);
            let Ok(meta_bytes) = serde_json::to_vec(&meta) else {
                return Err(storage);
            };
            let Ok(mut file) = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&paths.part)
            else {
                return Err(storage);
            };
            // Validators are persisted before the body arrives so a process killed
            // mid-transfer can later prove the bytes still belong to the same payload.
            fsutil::atomic_write(&paths.meta, &meta_bytes, true).map_err(|_| storage)?;
            if let Err(failure) = stream_into(&mut file, response, 0, spec.size) {
                drop(file);
                if failure.code == "archive_size_mismatch" {
                    reset_partial(paths);
                }
                return Err(failure);
            }
            drop(file);
        } else if status == 416 && offset > 0 {
            reset_partial(paths);
            return Err(Failure::new("range_not_satisfiable", "更新包续传失败"));
        } else {
            return Err(Failure::new("http_status", "更新服务器返回异常响应"));
        }

        // Evaluate whatever is now on disk, independent of which branch ran.
        let length = fsutil::file_len(&paths.part).unwrap_or(0);
        if length > spec.size {
            reset_partial(paths);
            return Err(Failure::new(
                "archive_size_mismatch",
                "更新包大小与清单不一致",
            ));
        }
        if length < spec.size {
            return Err(Failure::new("download_incomplete", "更新包下载不完整"));
        }
        if sha256_file(&paths.part).ok() == Some(spec.sha256) {
            finalize(paths)?;
            return Ok(());
        }
        // A full-size payload with the wrong hash is corrupt or tampered with: delete it.
        reset_partial(paths);
        return Err(Failure::new(
            "archive_hash_mismatch",
            "更新包完整性校验失败",
        ));
    }
}

/// Removes the whole updater temp tree after a committed update. Only called
/// once the single-instance lock is held and the update has been committed.
pub fn cleanup_work_root() {
    let _ = fs::remove_dir_all(work_root());
}
