//! Archive extraction, path validation, and manifest/SHA-256 verification for restore.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path};

use flate2::read::GzDecoder;
use protocol::{ensure_private_dir, hex_lower};
use sha2::{Digest, Sha256};
use tar::Archive;

use super::RestoreError;
use crate::backup::Manifest;

const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const COPY_BUFFER_BYTES: usize = 64 * 1024;

pub(super) struct ExtractedFile {
    pub(super) size: u64,
    pub(super) sha256: String,
}

pub(super) fn extract_and_verify(
    input: &Path,
    staging: &Path,
) -> Result<BTreeMap<String, ExtractedFile>, RestoreError> {
    let file = File::open(input)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);
    let mut manifest_bytes: Option<Vec<u8>> = None;
    let mut extracted = BTreeMap::new();

    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            return Err(RestoreError::InvalidArchive(
                "only regular file entries are allowed".into(),
            ));
        }
        let path = entry
            .path()
            .map_err(|error| RestoreError::InvalidArchive(error.to_string()))?
            .to_str()
            .ok_or_else(|| RestoreError::UnsafePath("<non-UTF-8 path>".into()))?
            .to_string();
        if path == "manifest.json" {
            if manifest_bytes.is_some() {
                return Err(RestoreError::ManifestInvalid(
                    "the archive contains more than one manifest.json".into(),
                ));
            }
            let mut bytes = Vec::new();
            entry
                .by_ref()
                .take(MAX_MANIFEST_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_MANIFEST_BYTES {
                return Err(RestoreError::ManifestInvalid(
                    "the manifest exceeds the size bound".into(),
                ));
            }
            manifest_bytes = Some(bytes);
            continue;
        }
        validate_archive_path(&path)?;
        if extracted.contains_key(&path) {
            return Err(RestoreError::InvalidArchive(format!(
                "duplicate archive entry {path}"
            )));
        }
        let staged_path = staging.join(&path);
        create_staged_parents(staging, &staged_path)?;
        let (size, sha256) = write_staged_entry(&mut entry, &staged_path)?;
        extracted.insert(path, ExtractedFile { size, sha256 });
    }
    let mut decoder = archive.into_inner();
    let mut remainder = [0u8; 8192];
    loop {
        let read = decoder
            .read(&mut remainder)
            .map_err(|error| RestoreError::InvalidArchive(error.to_string()))?;
        if read == 0 {
            break;
        }
    }

    let manifest_bytes = manifest_bytes.ok_or(RestoreError::ManifestMissing)?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| RestoreError::ManifestInvalid(error.to_string()))?;
    if manifest.format_version != 1 {
        return Err(RestoreError::UnsupportedFormat(manifest.format_version));
    }
    let mut listed = BTreeMap::new();
    for file in &manifest.files {
        validate_archive_path(&file.path)?;
        if listed.insert(file.path.as_str(), file).is_some() {
            return Err(RestoreError::ManifestInvalid(format!(
                "duplicate manifest path {}",
                file.path
            )));
        }
        let extracted_file = extracted.get(&file.path).ok_or_else(|| {
            RestoreError::ManifestInvalid(format!("manifest lists missing file {}", file.path))
        })?;
        if extracted_file.size != file.size_bytes {
            return Err(RestoreError::DigestMismatch(file.path.clone()));
        }
        if extracted_file.sha256 != file.sha256 {
            return Err(RestoreError::DigestMismatch(file.path.clone()));
        }
    }
    if listed.len() != extracted.len() {
        let extra = extracted
            .keys()
            .find(|path| !listed.contains_key(path.as_str()))
            .cloned()
            .unwrap_or_default();
        return Err(RestoreError::ManifestInvalid(format!(
            "archive entry {extra} is not listed in the manifest"
        )));
    }
    if !listed.contains_key("hub.sqlite") {
        return Err(RestoreError::ManifestInvalid(
            "the manifest does not list hub.sqlite".into(),
        ));
    }
    Ok(extracted)
}

/// Archive paths are relative to `$MYRLET_HOME/hub/` and limited to the Hub backup layout.
fn validate_archive_path(path: &str) -> Result<(), RestoreError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.ends_with('/')
        || path.contains('\\')
        || path.contains('\0')
    {
        return Err(RestoreError::UnsafePath(path.to_string()));
    }
    let segments: Vec<&str> = path.split('/').collect();
    if segments
        .iter()
        .any(|segment| segment.is_empty() || *segment == "." || *segment == "..")
    {
        return Err(RestoreError::UnsafePath(path.to_string()));
    }
    if segments
        .iter()
        .any(|segment| segment.starts_with(".myrlet-upload-"))
    {
        return Err(RestoreError::UnsafePath(path.to_string()));
    }
    let allowed = match segments.as_slice() {
        ["hub.sqlite"] | ["hub.yaml"] => true,
        ["archives", rest @ ..] if !rest.is_empty() => true,
        ["artifacts", rest @ ..] if rest.len() >= 2 => true,
        _ => false,
    };
    if !allowed {
        return Err(RestoreError::UnsafePath(path.to_string()));
    }
    Ok(())
}

fn create_staged_parents(staging: &Path, staged_path: &Path) -> Result<(), RestoreError> {
    let relative = staged_path
        .strip_prefix(staging)
        .map_err(|_| RestoreError::UnsafePath(staged_path.to_string_lossy().into_owned()))?;
    let mut current = staging.to_path_buf();
    if let Some(parent) = relative.parent() {
        for component in parent.components() {
            let Component::Normal(part) = component else {
                return Err(RestoreError::UnsafePath(
                    relative.to_string_lossy().into_owned(),
                ));
            };
            current.push(part);
            ensure_private_dir(&current)?;
        }
    }
    Ok(())
}

fn write_staged_entry<R: Read>(
    reader: &mut R,
    staged_path: &Path,
) -> Result<(u64, String), RestoreError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    let mut file = options.open(staged_path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
    let mut size = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    file.sync_all()?;
    Ok((size, hex_lower(hasher.finalize())))
}
