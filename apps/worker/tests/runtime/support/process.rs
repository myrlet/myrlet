//! Process fixtures: liveness probes, the leaked-group killer, and executable helper scripts.

/// Write an executable helper script (`0700`) and return its path.
pub fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).expect("create script dir");
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .expect("make script executable");
    }
    path
}

/// Whether a process with `pid` currently exists.
#[cfg(unix)]
pub fn process_alive(pid: i32) -> bool {
    // SAFETY: `kill(pid, 0)` only probes for the process; it accesses no memory.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Kill the owned process-group leader if the test fails before it is observed gone.
#[cfg(unix)]
pub struct KillOnDrop(pub i32);
#[cfg(unix)]
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if process_alive(self.0) {
            // SAFETY: negative pid targets the harness group; `kill` has no memory preconditions.
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
            // SAFETY: as above; also covers a leader that left its own group.
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }
}
