//! `myrlet doctor` read-only diagnostics: auth, Hub probe, clock, config, and permissions.

use std::os::unix::fs::PermissionsExt;

use protocol::{
    ensure_private_dir, save_admin_credentials, write_private_file_atomic, AdminCredentials,
    MyrletHome,
};

use crate::support::*;
use stub::*;

struct TestHome {
    _dir: tempfile::TempDir,
    home: MyrletHome,
}

impl TestHome {
    fn new() -> Self {
        let dir = private_tempdir();
        let home = MyrletHome::resolve(Some(dir.path())).unwrap();
        ensure_private_dir(&home.worker_dir()).unwrap();
        ensure_private_dir(&home.worker_tasks_dir()).unwrap();
        Self { _dir: dir, home }
    }

    async fn json_report(&self, url: &str) -> Value {
        let (code, out, err) = run_with_home(&["--json", "doctor"], url, None, self.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{err}");
        parse_json(&out)
    }

    fn path(&self) -> &Path {
        self._dir.path()
    }

    fn worker_credential(&self, credential: &str, hub_url: &str) {
        save_credentials(&self.home.worker_credentials(), credential, hub_url);
    }

    fn admin_credential(&self, credential_id: &str, token: &str, hub_url: &str) {
        let credentials = AdminCredentials {
            hub_origin: protocol::canonical_origin(hub_url).unwrap(),
            credential_id: credential_id.to_string(),
            tier: Some(protocol::ApiCredentialTier::Admin),
            token: token.to_string(),
        };
        save_admin_credentials(&self.home.admin_credentials(), &credentials).unwrap();
    }

    fn worker_config(&self, yaml: &str) {
        write_private_file_atomic(&self.home.worker_config(), yaml.as_bytes()).unwrap();
    }

    fn executable(&self, name: &str, mode: u32) -> PathBuf {
        let bin_dir = self.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let path = bin_dir.join(name);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    fn data_file(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn hub_database(&self, bytes: &[u8]) -> PathBuf {
        let hub_dir = self.path().join("hub");
        ensure_private_dir(&hub_dir).unwrap();
        let path = self.home.hub_database();
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        path
    }

    fn sparse_wal(&self, len: u64) -> PathBuf {
        let path = self.path().join("hub/hub.sqlite-wal");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&path)
            .unwrap();
        file.set_len(len).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        path
    }

    fn set_mode(&self, relative: &str, mode: u32) {
        let path = if relative.is_empty() {
            self.path().to_path_buf()
        } else {
            self.path().join(relative)
        };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

fn acp_config(path: &Path) -> String {
    format!(
        "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: acp\n    name: test-acp\n    path: {}\n    args: [\"acp\"]\n",
        path.display()
    )
}

fn parse_json(out: &str) -> Value {
    serde_json::from_str(out).unwrap_or_else(|error| panic!("not JSON ({error}): {out}"))
}

fn check<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == id)
        .unwrap_or_else(|| panic!("missing check {id}: {report}"))
}

fn assert_no_secret(outputs: &[&str], secrets: &[&str]) {
    for secret in secrets {
        for output in outputs {
            assert!(!output.contains(secret), "leaked {secret:?} in: {output}");
        }
    }
}

mod credentials;
mod local;
mod oauth;
mod reporting;
mod stub;
