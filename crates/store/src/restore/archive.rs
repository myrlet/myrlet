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
/// Pre-manifest bound on decompressed member bytes. Stops a hostile tar.gz from filling
/// the disk before SHA-256 and manifest checks run. This is not a documented product quota;
/// legitimate backups at or below this size restore unchanged.
pub(crate) const MAX_RESTORE_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024 * 1024;

pub(super) struct ExtractedFile {
    pub(super) size: u64,
    pub(super) sha256: String,
}

pub(super) fn extract_and_verify(
    input: &Path,
    staging: &DirHandle,
) -> Result<BTreeMap<String, ExtractedFile>, RestoreError> {
    extract_and_verify_limited(input, staging, MAX_RESTORE_EXTRACTED_BYTES)
}

fn extract_and_verify_limited(
    input: &Path,
    staging: &DirHandle,
    extracted_byte_limit: u64,
) -> Result<BTreeMap<String, ExtractedFile>, RestoreError> {
    let file = File::open(input)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);
    let mut manifest: Option<Manifest> = None;
    let mut extracted = BTreeMap::new();
    let mut extracted_bytes = 0u64;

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
        account_extracted_bytes(&mut extracted_bytes, entry.size(), extracted_byte_limit)?;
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

pub(crate) fn account_extracted_bytes(
    total: &mut u64,
    adding: u64,
    limit: u64,
) -> Result<(), RestoreError> {
    match total.checked_add(adding) {
        Some(next) if next <= limit => {
            *total = next;
            Ok(())
        }
        _ => Err(RestoreError::InvalidArchive(format!(
            "extracted archive bytes exceed the {limit} byte restore limit"
        ))),
    }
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

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::write::GzEncoder;
    use flate2::Compression;
    use sha2::{Digest, Sha256};
    use tar::{Builder, Header};

    use super::super::fsops::DirHandle;
    use super::*;

    fn digest(bytes: &[u8]) -> String {
        hex_lower(Sha256::digest(bytes))
    }

    fn manifest_for(files: &[(&str, &[u8])]) -> Vec<u8> {
        let listed: Vec<_> = files
            .iter()
            .map(|(path, bytes)| {
                serde_json::json!({
                    "path": path,
                    "sizeBytes": bytes.len(),
                    "sha256": digest(bytes),
                })
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({
            "formatVersion": 1,
            "createdAtMs": 1,
            "hubVersion": "test",
            "files": listed,
            "excluded": [],
        }))
        .unwrap()
    }

    fn write_archive(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let mut bytes = Vec::new();
        {
            let encoder = GzEncoder::new(&mut bytes, Compression::default());
            let mut builder = Builder::new(encoder);
            for (path, body) in entries {
                let mut header = Header::new_gnu();
                header.set_path(path).unwrap();
                header.set_size(body.len() as u64);
                header.set_mode(0o600);
                header.set_cksum();
                builder.append(&header, *body).unwrap();
            }
            let encoder = builder.into_inner().unwrap();
            encoder.finish().unwrap();
        }
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    #[test]
    fn extracted_byte_accounting_rejects_the_next_byte_past_the_limit() {
        let mut total = 8u64;
        account_extracted_bytes(&mut total, 8, 16).unwrap();
        assert_eq!(total, 16);
        let error = account_extracted_bytes(&mut total, 1, 16).unwrap_err();
        assert!(matches!(error, RestoreError::InvalidArchive(message) if message.contains("16")));
        assert!(account_extracted_bytes(&mut 0, u64::MAX, u64::MAX).is_ok());
        assert!(account_extracted_bytes(&mut 1, u64::MAX, u64::MAX).is_err());
    }

    #[test]
    fn unpack_stops_before_staging_when_declared_bytes_exceed_the_cap() {
        let sqlite = vec![b'x'; 32];
        let manifest = manifest_for(&[("hub.sqlite", &sqlite)]);
        let archive = write_archive(&[("manifest.json", &manifest), ("hub.sqlite", &sqlite)]);
        let root = tempfile::tempdir().unwrap();
        let staging = DirHandle::open(root.path()).unwrap();
        let limit = manifest.len() as u64;
        let error = match extract_and_verify_limited(archive.path(), &staging, limit) {
            Err(error) => error,
            Ok(_) => panic!("over-cap archive was accepted"),
        };
        assert!(
            matches!(error, RestoreError::InvalidArchive(ref message) if message.contains("restore limit")),
            "{error}"
        );
        let names = staging.read_names().unwrap();
        assert!(
            names.iter().all(|name| name != "hub.sqlite"),
            "over-cap member was staged: {names:?}"
        );
    }

    #[test]
    fn unpack_within_the_cap_still_verifies_the_manifest() {
        let sqlite = b"sqlite-bytes";
        let manifest = manifest_for(&[("hub.sqlite", sqlite)]);
        let archive = write_archive(&[("manifest.json", &manifest), ("hub.sqlite", sqlite)]);
        let root = tempfile::tempdir().unwrap();
        let staging = DirHandle::open(root.path()).unwrap();
        let limit = (manifest.len() + sqlite.len()) as u64;
        let extracted = extract_and_verify_limited(archive.path(), &staging, limit).unwrap();
        assert_eq!(
            extracted.get("hub.sqlite").unwrap().size,
            sqlite.len() as u64
        );
        assert_eq!(extracted.get("hub.sqlite").unwrap().sha256, digest(sqlite));
    }
}
