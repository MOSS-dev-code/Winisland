// Modified by MOSS-dev-code, 2026-12;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use zip::ZipArchive;

use crate::crypto::sha256_file;
use crate::failure::Failure;
use crate::manifest::Manifest;

const COPY_CHUNK: usize = 64 * 1024;

/// Extracts the archive into a fresh staging directory and proves that staging
/// contains exactly the signed file set with matching sizes and SHA256 hashes.
/// Nothing from staging may be installed unless this succeeds.
pub fn prepare_staging(
    archive_path: &Path,
    manifest: &Manifest,
    staging_dir: &Path,
) -> Result<(), Failure> {
    let result = extract_and_verify(archive_path, manifest, staging_dir);
    if result.is_err() {
        let _ = fs::remove_dir_all(staging_dir);
    }
    result
}

fn extract_failed() -> Failure {
    Failure::new("archive_extract_failed", "更新包解压失败")
}

fn staging_verify_failed() -> Failure {
    Failure::new("staging_verify_failed", "更新包文件完整性校验失败")
}

fn extract_and_verify(
    archive_path: &Path,
    manifest: &Manifest,
    staging_dir: &Path,
) -> Result<(), Failure> {
    let staging_unavailable = Failure::new("staging_unavailable", "无法准备更新暂存目录");
    if staging_dir.exists() {
        fs::remove_dir_all(staging_dir).map_err(|_| staging_unavailable)?;
    }
    fs::create_dir_all(staging_dir).map_err(|_| staging_unavailable)?;

    let archive_file = File::open(archive_path)
        .map_err(|_| Failure::new("archive_unreadable", "无法读取更新包"))?;
    let mut archive = ZipArchive::new(archive_file)
        .map_err(|_| Failure::new("archive_invalid", "更新包格式无效"))?;
    let mismatch = Failure::new("archive_contents_mismatch", "更新包内容与清单不一致");
    // The archive entry count must match the signed list exactly; this also bounds
    // how many entries we will ever read (zip bomb guard).
    if archive.len() != manifest.files.len() {
        return Err(mismatch);
    }
    let mut seen: HashSet<String> = HashSet::with_capacity(manifest.files.len());
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|_| Failure::new("archive_invalid", "更新包格式无效"))?;
        let name = entry.name().to_owned();
        // Only regular files are allowed: no directories, symlinks, devices, or encrypted entries.
        if entry.encrypted() || entry.is_dir() || entry.is_symlink() || !entry.is_file() {
            return Err(mismatch);
        }
        if let Some(mode) = entry.unix_mode() {
            let kind = mode & 0o170000;
            if kind != 0 && kind != 0o100000 {
                return Err(mismatch);
            }
        }
        let Some(spec) = manifest.files.iter().find(|file| file.path == name) else {
            return Err(mismatch);
        };
        // The declared uncompressed size must already match the signed size; the
        // actual stream is additionally capped below.
        if entry.size() != spec.size {
            return Err(mismatch);
        }
        let Some(enclosed) = entry.enclosed_name() else {
            return Err(mismatch);
        };
        if enclosed != Path::new(&spec.path) {
            return Err(mismatch);
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(mismatch);
        }

        let destination = staging_dir.join(&spec.path);
        let Some(parent) = destination.parent() else {
            return Err(extract_failed());
        };
        fs::create_dir_all(parent).map_err(|_| extract_failed())?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)
            .map_err(|_| extract_failed())?;
        let mut limited = (&mut entry).take(spec.size.saturating_add(1));
        let mut buffer = [0u8; COPY_CHUNK];
        let mut written = 0u64;
        loop {
            let count = limited.read(&mut buffer).map_err(|_| extract_failed())?;
            if count == 0 {
                break;
            }
            output
                .write_all(&buffer[..count])
                .map_err(|_| extract_failed())?;
            written += count as u64;
        }
        output.flush().map_err(|_| extract_failed())?;
        drop(output);
        if written != spec.size {
            return Err(mismatch);
        }
    }
    if seen.len() != manifest.files.len() {
        return Err(mismatch);
    }

    // Re-enumerate what actually landed on disk: the file set must equal the
    // signed list, with no missing, extra, or aliased entries.
    let mut actual = Vec::new();
    enumerate_staging(staging_dir, "", &mut actual).map_err(|_| staging_verify_failed())?;
    if actual.len() != manifest.files.len() {
        return Err(Failure::new(
            "staging_files_mismatch",
            "更新包文件集合与清单不一致",
        ));
    }
    let mut expected: Vec<String> = manifest
        .files
        .iter()
        .map(|file| file.path.clone())
        .collect();
    expected.sort();
    actual.sort();
    if actual != expected {
        return Err(Failure::new(
            "staging_files_mismatch",
            "更新包文件集合与清单不一致",
        ));
    }
    for spec in &manifest.files {
        let path = staging_dir.join(&spec.path);
        let meta = fs::symlink_metadata(&path).map_err(|_| staging_verify_failed())?;
        if !meta.file_type().is_file() || meta.len() != spec.size {
            return Err(staging_verify_failed());
        }
        if sha256_file(&path).ok() != Some(spec.sha256) {
            return Err(staging_verify_failed());
        }
    }
    Ok(())
}

fn enumerate_staging(dir: &Path, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid file name"))?;
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if kind.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "symlink in staging",
            ));
        }
        if kind.is_dir() {
            enumerate_staging(&entry.path(), &relative, out)?;
        } else if kind.is_file() {
            out.push(relative);
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-regular file",
            ));
        }
    }
    Ok(())
}
