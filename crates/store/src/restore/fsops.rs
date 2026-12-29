//! Directory-handle filesystem operations for offline restore.
//!
//! The restore target is opened once as a directory descriptor and every privileged clear,
//! install, rollback, ownership, and recursive removal operation runs relative to that
//! descriptor, so no path is re-resolved after verification. Directory enumeration always
//! opens a fresh open file description so repeated reads start at the beginning.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

/// The identity and type fields needed from one `fstatat` entry.
#[derive(Debug, Clone, Copy)]
pub(super) struct EntryStat {
    pub(super) dev: u64,
    pub(super) ino: u64,
    pub(super) nlink: u64,
    pub(super) is_dir: bool,
    pub(super) uid: u32,
    pub(super) gid: u32,
}

/// An opened directory descriptor with descriptor-relative operations.
pub(super) struct DirHandle {
    file: File,
}

impl DirHandle {
    /// Open an existing directory without following a final symlink.
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let c_path = path_cstring(path)?;
        // SAFETY: c_path is a valid NUL-terminated path and the returned descriptor is
        // checked before becoming owned by a File.
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd was just opened successfully and is uniquely owned here.
        let file = unsafe { File::from_raw_fd(fd) };
        Ok(Self { file })
    }

    /// Open a fresh descriptor for this same directory with an independent file offset.
    pub(super) fn reopen(&self) -> io::Result<Self> {
        let dot = CString::new(".").map_err(|_| io::Error::other("invalid dot name"))?;
        // SAFETY: dot is NUL-terminated and self.fd() is a live directory descriptor.
        let fd = unsafe {
            libc::openat(
                self.fd(),
                dot.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd was just opened successfully and is uniquely owned here.
        let file = unsafe { File::from_raw_fd(fd) };
        Ok(Self { file })
    }

    pub(super) fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    pub(super) fn metadata(&self) -> io::Result<Metadata> {
        self.file.metadata()
    }

    pub(super) fn sync_all(&self) -> io::Result<()> {
        self.file.sync_all()
    }

    /// Read every direct child name except `.` and `..` from a fresh enumeration.
    pub(super) fn read_names(&self) -> io::Result<Vec<OsString>> {
        let reopened = self.reopen()?;
        // SAFETY: reopened owns a fresh valid directory descriptor and transfers ownership to
        // fdopendir on success.
        let raw_fd = reopened.file.into_raw_fd();
        // SAFETY: raw_fd is a valid open directory descriptor; fdopendir adopts it on success.
        let directory = unsafe { libc::fdopendir(raw_fd) };
        if directory.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: fdopendir failed, so raw_fd has not been adopted and must be closed.
            unsafe { libc::close(raw_fd) };
            return Err(error);
        }
        let mut names = Vec::new();
        loop {
            clear_errno();
            // SAFETY: directory is a live DIR pointer returned by fdopendir; readdir yields
            // either null or a valid dirent until the next call.
            let entry = unsafe { libc::readdir(directory) };
            if entry.is_null() {
                let error = current_errno();
                if error != 0 {
                    // SAFETY: directory is live and owned by this function.
                    unsafe { libc::closedir(directory) };
                    return Err(io::Error::from_raw_os_error(error));
                }
                break;
            }
            // SAFETY: readdir returned a non-null dirent with a NUL-terminated d_name.
            let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if bytes != b"." && bytes != b".." {
                names.push(OsString::from_vec(bytes.to_vec()));
            }
        }
        // SAFETY: directory is live and owned by this function.
        unsafe { libc::closedir(directory) };
        Ok(names)
    }

    /// Open one child directory without following symlinks.
    pub(super) fn open_child_dir(&self, name: &OsStr) -> io::Result<Self> {
        let c_name = name_cstring(name)?;
        // SAFETY: c_name is NUL-terminated and the parent directory descriptor is live.
        let fd = unsafe {
            libc::openat(
                self.fd(),
                c_name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd was just opened successfully and is uniquely owned here.
        let file = unsafe { File::from_raw_fd(fd) };
        Ok(Self { file })
    }

    /// Create (or verify) a private child directory and return its handle.
    pub(super) fn ensure_subdir(&self, name: &OsStr) -> io::Result<Self> {
        let c_name = name_cstring(name)?;
        // SAFETY: c_name is NUL-terminated and the parent directory descriptor is live.
        let result = unsafe { libc::mkdirat(self.fd(), c_name.as_ptr(), 0o700) };
        if result != 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        let child = self.open_child_dir(name)?;
        verify_created_dir(&child)?;
        Ok(child)
    }

    /// Create a new private file in this directory, failing if it already exists.
    pub(super) fn create_file_new(&self, name: &OsStr) -> io::Result<File> {
        let c_name = name_cstring(name)?;
        // SAFETY: c_name is NUL-terminated and the directory descriptor is live; the
        // returned descriptor is checked before becoming owned by a File.
        let fd = unsafe {
            libc::openat(
                self.fd(),
                c_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd was just opened successfully and is uniquely owned here.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// Open an existing child regular file read-only without following symlinks.
    pub(super) fn open_file_read(&self, name: &OsStr) -> io::Result<File> {
        let c_name = name_cstring(name)?;
        // SAFETY: c_name is NUL-terminated and the directory descriptor is live; the
        // returned descriptor is checked before becoming owned by a File.
        let fd = unsafe {
            libc::openat(
                self.fd(),
                c_name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd was just opened successfully and is uniquely owned here.
        let file = unsafe { File::from_raw_fd(fd) };
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "restore staging entry is not a regular file",
            ));
        }
        Ok(file)
    }

    /// Create one uniquely named private child directory for temporary restore state.
    pub(super) fn create_child_temp_dir(&self, prefix: &str) -> io::Result<(Self, OsString)> {
        for _ in 0..32 {
            let name = OsString::from(format!("{prefix}{:016x}", rand::random::<u64>()));
            let c_name = name_cstring(&name)?;
            // SAFETY: c_name is NUL-terminated and the parent directory descriptor is live.
            let result = unsafe { libc::mkdirat(self.fd(), c_name.as_ptr(), 0o700) };
            if result == 0 {
                let child = self.open_child_dir(&name)?;
                verify_created_dir(&child)?;
                return Ok((child, name));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "temporary restore directory name collision",
        ))
    }

    /// Rename one child of this directory to one child of `destination`.
    pub(super) fn rename_to(&self, name: &OsStr, destination: &DirHandle) -> io::Result<()> {
        let name = name_cstring(name)?;
        // SAFETY: both directory descriptors are live and the name is NUL-terminated.
        let result =
            unsafe { libc::renameat(self.fd(), name.as_ptr(), destination.fd(), name.as_ptr()) };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Remove one child, recursively when it is a directory, without following symlinks.
    pub(super) fn remove_entry_recursive(&self, name: &OsStr) -> io::Result<()> {
        let stat = self.entry_stat(name)?;
        if stat.is_dir {
            let child = self.open_child_dir(name)?;
            for child_name in child.read_names()? {
                child.remove_entry_recursive(&child_name)?;
            }
        }
        self.unlink(name, stat.is_dir)
    }

    /// Give every descendant of this directory the requested owner and group.
    pub(super) fn chown_tree(&self, uid: u32, gid: u32) -> io::Result<()> {
        for name in self.read_names()? {
            let stat = self.entry_stat(&name)?;
            if stat.uid != uid || stat.gid != gid {
                let c_name = name_cstring(&name)?;
                // SAFETY: c_name is NUL-terminated and the directory descriptor is live.
                let result = unsafe {
                    libc::fchownat(
                        self.fd(),
                        c_name.as_ptr(),
                        uid,
                        gid,
                        libc::AT_SYMLINK_NOFOLLOW,
                    )
                };
                if result != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if stat.is_dir {
                let child = self.open_child_dir(&name)?;
                child.chown_tree(uid, gid)?;
            }
        }
        // Persist staged directory entries bottom-up before the swap.
        self.sync_all()
    }

    pub(super) fn entry_stat(&self, name: &OsStr) -> io::Result<EntryStat> {
        let c_name = name_cstring(name)?;
        // SAFETY: zeroed stat is valid output storage for fstatat.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: c_name is NUL-terminated and the directory descriptor and stat pointer are
        // valid for this call.
        let result = unsafe {
            libc::fstatat(
                self.fd(),
                c_name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(EntryStat {
            dev: stat.st_dev as u64,
            ino: stat.st_ino as u64,
            nlink: stat.st_nlink as u64,
            is_dir: (stat.st_mode & libc::S_IFMT) == libc::S_IFDIR,
            uid: stat.st_uid,
            gid: stat.st_gid,
        })
    }

    fn unlink(&self, name: &OsStr, directory: bool) -> io::Result<()> {
        let c_name = name_cstring(name)?;
        let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
        // SAFETY: c_name is NUL-terminated and the directory descriptor is live.
        let result = unsafe { libc::unlinkat(self.fd(), c_name.as_ptr(), flags) };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// A uniquely named temporary child directory whose cleanup is descriptor-relative.
pub(super) struct TempDirHandle<'parent> {
    cleanup_parent: Option<&'parent DirHandle>,
    name: OsString,
    dir: DirHandle,
}

impl<'parent> TempDirHandle<'parent> {
    pub(super) fn create(parent: &'parent DirHandle, prefix: &str) -> io::Result<Self> {
        let (dir, name) = parent.create_child_temp_dir(prefix)?;
        Ok(Self {
            cleanup_parent: Some(parent),
            name,
            dir,
        })
    }

    pub(super) fn dir(&self) -> &DirHandle {
        &self.dir
    }

    pub(super) fn name(&self) -> &OsStr {
        &self.name
    }

    /// Remove all remaining contents and the directory entry if it still names this handle.
    pub(super) fn cleanup(&mut self) -> io::Result<()> {
        let Some(parent) = self.cleanup_parent else {
            return Ok(());
        };
        for name in self.dir.read_names()? {
            self.dir.remove_entry_recursive(&name)?;
        }
        let dir_meta = self.dir.metadata()?;
        match parent.entry_stat(&self.name) {
            Ok(entry) if entry.dev == dir_meta.dev() && entry.ino == dir_meta.ino() => {
                parent.unlink(&self.name, true)?;
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        self.cleanup_parent = None;
        Ok(())
    }

    /// Keep the directory in place and return its name, disarming cleanup.
    pub(super) fn preserve(mut self) -> OsString {
        self.cleanup_parent = None;
        std::mem::take(&mut self.name)
    }
}

impl Drop for TempDirHandle<'_> {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

/// Open a regular file relative to a directory descriptor without following symlinks.
pub(super) fn open_new_or_existing_lock(parent: &DirHandle, name: &str) -> io::Result<File> {
    let c_name = CString::new(name).map_err(|_| io::Error::other("invalid lock file name"))?;
    // SAFETY: c_name is NUL-terminated and parent is a live directory descriptor; the
    // returned descriptor is checked before becoming owned by a File.
    let fd = unsafe {
        libc::openat(
            parent.fd(),
            c_name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd was just opened successfully and is uniquely owned here.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Change the owner/group of an open descriptor.
pub(super) fn chown_fd(file: &File, uid: u32, gid: u32) -> io::Result<()> {
    // SAFETY: file holds a live descriptor; fchown only reads the descriptor and numeric IDs.
    let result = unsafe { libc::fchown(file.as_raw_fd(), uid, gid) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn verify_created_dir(handle: &DirHandle) -> io::Result<()> {
    let metadata = handle.metadata()?;
    let mode = metadata.permissions().mode();
    // SAFETY: geteuid takes no arguments and only reads the current process credential.
    let euid = unsafe { libc::geteuid() };
    if mode & 0o077 != 0 || metadata.uid() != euid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "restore temporary directory is not private to this process",
        ));
    }
    Ok(())
}

fn path_cstring(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("path contains a NUL byte"))
}

fn name_cstring(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::other("name contains a NUL byte"))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn clear_errno() {
    // SAFETY: __errno_location returns the valid thread-local errno pointer.
    unsafe { *libc::__errno_location() = 0 };
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn current_errno() -> i32 {
    // SAFETY: __errno_location returns a valid pointer; reading it is thread-local.
    unsafe { *libc::__errno_location() }
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
fn clear_errno() {
    // SAFETY: __error returns the valid thread-local errno pointer.
    unsafe { *libc::__error() = 0 };
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
fn current_errno() -> i32 {
    // SAFETY: __error returns a valid pointer; reading it is thread-local.
    unsafe { *libc::__error() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_leaves_a_replacement_directory_in_place() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let parent = DirHandle::open(root.path())?;
        let mut temp = TempDirHandle::create(&parent, "stage-")?;
        let path = root.path().join(temp.name());
        std::fs::write(path.join("staged"), b"data")?;
        std::fs::rename(&path, root.path().join("moved"))?;
        std::fs::create_dir(&path)?;
        temp.cleanup()?;
        assert!(temp.dir().read_names()?.is_empty());
        drop(temp);
        assert!(path.is_dir());
        Ok(())
    }

    #[test]
    fn preserve_keeps_backup_contents_after_drop() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let parent = DirHandle::open(root.path())?;
        let temp = TempDirHandle::create(&parent, "backup-")?;
        std::fs::write(root.path().join(temp.name()).join("old"), b"data")?;
        let backup = root.path().join(temp.preserve());
        assert_eq!(std::fs::read(backup.join("old"))?, b"data");
        Ok(())
    }

    #[test]
    fn repeated_enumeration_starts_from_the_beginning() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::write(root.path().join("alpha"), b"a")?;
        std::fs::write(root.path().join("beta"), b"b")?;
        let handle = DirHandle::open(root.path())?;
        let mut first = handle.read_names()?;
        let mut second = handle.read_names()?;
        first.sort();
        second.sort();
        assert_eq!(first, second);
        assert_eq!(first.len(), 2);
        Ok(())
    }
}
