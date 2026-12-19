//! Archive extraction, path validation, and manifest/SHA-256 verification for restore.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use flate2::read::GzDecoder;
use protocol::hex_lower;
use sha2::{Digest, Sha256};
use tar::Archive;

use super::fsops::DirHandle;
use super::RestoreError;
use crate::backup::Manifest;

const COPY_BUFFER_BYTES: usize = 64 * 1024;

pub(super) struct ExtractedFile {
    pub(super) size: u64,
    pub(super) sha256: String,
}

pub(super) fn extract_and_verify(
    input: &Path,
    staging: &DirHandle,
) -> Result<BTreeMap<String, ExtractedFile>, RestoreError> {
    let file = File::open(input)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);
    let mut manifest: Option<Manifest> = None;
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
            if manifest.is_some() {
                return Err(RestoreError::ManifestInvalid(
                    "the archive contains more than one manifest.json".into(),
                ));
            }
            let parsed: Manifest = serde_json::from_reader(&mut entry)
                .map_err(|error| RestoreError::ManifestInvalid(error.to_string()))?;
            let mut remainder = [0u8; 1024];
            while entry.read(&mut remainder)? != 0 {}
            manifest = Some(parsed);
            continue;
        }
        validate_archive_path(&path)?;
        if extracted.contains_key(&path) {
            return Err(RestoreError::InvalidArchive(format!(
                "duplicate archive entry {path}"
            )));
        }
        let (size, sha256) = write_staged_entry(&mut entry, staging, &path)?;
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

    let manifest = manifest.ok_or(RestoreError::ManifestMissing)?;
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

fn write_staged_entry<R: Read>(
    reader: &mut R,
    staging: &DirHandle,
    path: &str,
) -> Result<(u64, String), RestoreError> {
    let (parent, file_name) = staged_parent(staging, path)?;
    let mut file = parent.create_file_new(&file_name)?;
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

fn staged_parent(staging: &DirHandle, path: &str) -> Result<(DirHandle, OsString), RestoreError> {
    let segments: Vec<&str> = path.split('/').collect();
    let (file_name, parents) = segments
        .split_last()
        .ok_or_else(|| RestoreError::UnsafePath(path.to_string()))?;
    let mut current = staging.reopen()?;
    for segment in parents {
        current = current.ensure_subdir(OsStr::new(segment))?;
    }
    Ok((current, OsString::from(file_name)))
}
