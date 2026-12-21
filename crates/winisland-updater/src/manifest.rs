// Modified by MOSS-dev-code, 2026-12;
use std::collections::HashSet;
use std::fmt;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use url::Url;

use crate::crypto::hex_decode_array;
use crate::failure::Failure;
use crate::net;

/// Production trust root. The matching private key never ships with WinIsland.
pub const UPDATE_PUBLIC_KEY_HEX: &str =
    "c1d658c2f8f45b688d54b8e4994ababf4a39c3f8499d83e7e9c2b85cb13c4b7b";

pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
pub const MAX_SIGNATURE_BYTES: u64 = 1024;
pub const MAX_ARCHIVE_SIZE: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_TOTAL_UNCOMPRESSED: u64 = 2 * 1024 * 1024 * 1024;
pub const MAX_FILES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    /// Strict numeric version: three dot-separated decimal components without
    /// leading zeroes, signs, whitespace, or pre-release/build suffixes.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let major = parse_component(parts.next()?)?;
        let minor = parse_component(parts.next()?)?;
        let patch = parse_component(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

fn parse_component(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 20 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if text.len() > 1 && text.starts_with('0') {
        return None;
    }
    text.parse::<u64>().ok()
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    schema: u32,
    channel: String,
    version: String,
    published_at: String,
    archive: RawArchive,
    files: Vec<RawFile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawArchive {
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Clone)]
pub struct ArchiveSpec {
    pub url: Url,
    pub size: u64,
    pub sha256: [u8; 32],
    pub sha256_hex: String,
}

#[derive(Debug, Clone)]
pub struct FileSpec {
    pub path: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct Manifest {
    pub version: Version,
    pub version_text: String,
    pub archive: ArchiveSpec,
    pub files: Vec<FileSpec>,
}

/// Verifies the raw manifest bytes against the embedded Ed25519 public key using
/// `verify_strict`. The signature is detached and stored at `<manifest-url>.sig`.
pub fn verify_manifest_signature(
    manifest_bytes: &[u8],
    signature_text: &str,
) -> Result<(), Failure> {
    let invalid = Failure::new("signature_invalid", "更新清单签名校验失败");
    let Some(signature_bytes) = hex_decode_array::<64>(signature_text.trim()) else {
        return Err(invalid);
    };
    let Some(key_bytes) = hex_decode_array::<32>(UPDATE_PUBLIC_KEY_HEX) else {
        return Err(invalid);
    };
    let Ok(verifying_key) = VerifyingKey::from_bytes(&key_bytes) else {
        return Err(invalid);
    };
    let signature = Signature::from_bytes(&signature_bytes);
    verifying_key
        .verify_strict(manifest_bytes, &signature)
        .map_err(|_| invalid)
}

/// Signature URL is the manifest URL with `.sig` appended to its path, before
/// any query string. Fragments are rejected for manifest endpoints earlier.
pub fn signature_url(manifest_url: &Url) -> Option<Url> {
    let text = manifest_url.as_str();
    if text.contains('#') {
        return None;
    }
    let (base, query) = match text.find('?') {
        Some(index) => (&text[..index], &text[index..]),
        None => (text, ""),
    };
    Url::parse(&format!("{base}.sig{query}")).ok()
}

pub fn is_safe_relative_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 240 || path.starts_with('/') || path.ends_with('/') {
        return false;
    }
    // Backslashes, drive letters, alternate data streams, and UNC prefixes never
    // appear in a manifest path; both separators must stay unambiguous.
    if path.contains('\\') || path.contains(':') {
        return false;
    }
    let mut components = 0usize;
    for component in path.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return false;
        }
        if component.starts_with(' ') || component.ends_with('.') || component.ends_with(' ') {
            return false;
        }
        if component
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return false;
        }
        let stem = component
            .split('.')
            .next()
            .unwrap_or(component)
            .to_ascii_uppercase();
        let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'));
        if reserved {
            return false;
        }
        components += 1;
        if components > 8 {
            return false;
        }
    }
    true
}

impl Manifest {
    /// Validates the structure of an already signature-verified manifest and
    /// resolves every URL it references.
    pub fn parse(
        manifest_bytes: &[u8],
        manifest_url: &Url,
        require_loopback: bool,
    ) -> Result<Self, Failure> {
        let malformed = Failure::new("manifest_malformed", "更新清单格式无效");
        let raw: RawManifest = serde_json::from_slice(manifest_bytes).map_err(|_| malformed)?;
        if raw.schema != 1 {
            return Err(Failure::new("manifest_schema", "更新清单版本不受支持"));
        }
        if raw.channel != "stable" {
            return Err(Failure::new("manifest_channel", "更新清单频道不受支持"));
        }
        let version = Version::parse(&raw.version).ok_or(Failure::new(
            "manifest_version_invalid",
            "更新清单版本号无效",
        ))?;
        if raw.published_at.is_empty() {
            return Err(malformed);
        }

        if raw.archive.size == 0 || raw.archive.size > MAX_ARCHIVE_SIZE {
            return Err(Failure::new(
                "manifest_archive_invalid",
                "更新清单归档信息无效",
            ));
        }
        let archive_sha = hex_decode_array::<32>(&raw.archive.sha256).ok_or(Failure::new(
            "manifest_archive_invalid",
            "更新清单归档信息无效",
        ))?;
        if raw.archive.url.is_empty() {
            return Err(Failure::new(
                "manifest_archive_invalid",
                "更新清单归档地址无效",
            ));
        }
        let archive_url = manifest_url
            .join(&raw.archive.url)
            .map_err(|_| Failure::new("manifest_archive_invalid", "更新清单归档地址无效"))?;
        net::validate_fetch_url(&archive_url, require_loopback)
            .map_err(|_| Failure::new("manifest_archive_invalid", "更新清单归档地址无效"))?;

        let files_invalid = Failure::new("manifest_files_invalid", "更新清单文件列表无效");
        if raw.files.is_empty() || raw.files.len() > MAX_FILES {
            return Err(files_invalid);
        }
        let mut files = Vec::with_capacity(raw.files.len());
        let mut seen: HashSet<String> = HashSet::with_capacity(raw.files.len());
        let mut total = 0u64;
        for item in raw.files {
            if !is_safe_relative_path(&item.path) {
                return Err(files_invalid);
            }
            if !seen.insert(item.path.to_ascii_lowercase()) {
                return Err(files_invalid);
            }
            let over_limit = Failure::new("manifest_files_invalid", "更新清单文件总大小超出限制");
            total = total.checked_add(item.size).ok_or(over_limit)?;
            if total > MAX_TOTAL_UNCOMPRESSED {
                return Err(over_limit);
            }
            let sha = hex_decode_array::<32>(&item.sha256).ok_or(files_invalid)?;
            files.push(FileSpec {
                path: item.path,
                size: item.size,
                sha256: sha,
            });
        }
        // A manifest path cannot be both a file and the directory of another file.
        for file in &files {
            let lower = file.path.to_ascii_lowercase();
            let mut offset = 0usize;
            while let Some(position) = lower[offset..].find('/') {
                offset += position;
                if seen.contains(&lower[..offset]) {
                    return Err(files_invalid);
                }
                offset += 1;
            }
        }
        let has_main = files.iter().any(|file| file.path == "WinIsland.exe");
        let has_updater = files.iter().any(|file| file.path == "WinIslandUpdater.exe");
        if !has_main || !has_updater {
            return Err(Failure::new(
                "manifest_files_invalid",
                "更新清单缺少必需的程序文件",
            ));
        }

        Ok(Self {
            version_text: version.to_string(),
            version,
            archive: ArchiveSpec {
                url: archive_url,
                size: raw.archive.size,
                sha256: archive_sha,
                sha256_hex: raw.archive.sha256.to_ascii_lowercase(),
            },
            files,
        })
    }
}
