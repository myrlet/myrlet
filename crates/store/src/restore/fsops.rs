//! Directory-handle filesystem operations for offline restore.
//!
//! The restore target is opened once as a directory descriptor and every privileged clear,
//! install, rollback, ownership, and recursive removal operation runs relative to that
//! descriptor, so no path is re-resolved after verification.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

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

    pub(super) fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    pub(super) fn metadata(&self) -> io::Result<Metadata> {
        self.file.metadata()
    }

    pub(super) fn sync_all(&self) -> io::Result<()> {
        self.file.sync_all()
    }

    /// Read every direct child name except `.` and `..` from this directory descriptor.
    pub(super) fn read_names(&self) -> io::Result<Vec<OsString>> {
        // SAFETY: dup duplicates this valid directory descriptor and returns -1 on failure.
        let duplicate = unsafe { libc::dup(self.fd()) };
        if duplicate < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: duplicate is a valid open directory descriptor; fdopendir adopts it on
        // success. On failure duplicate is still owned by us.
        let directory = unsafe { libc::fdopendir(duplicate) };
        if directory.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: fdopendir failed, so duplicate has not been adopted and must be closed.
            unsafe { libc::close(duplicate) };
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

    /// Rename one child of this directory to one child of `destination`.
    pub(super) fn rename_to(
        &self,
        name: &OsStr,
        destination: &DirHandle,
        new_name: &OsStr,
    ) -> io::Result<()> {
        let source_name = name_cstring(name)?;
        let destination_name = name_cstring(new_name)?;
        // SAFETY: both directory descriptors are live and both C strings are NUL-terminated.
        let result = unsafe {
            libc::renameat(
                self.fd(),
                source_name.as_ptr(),
                destination.fd(),
                destination_name.as_ptr(),
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Remove one child, recursively when it is a directory, without following symlinks.
    pub(super) fn remove_entry_recursive(&self, name: &OsStr) -> io::Result<()> {
        let stat = self.fstatat(name)?;
        if is_directory(&stat) {
            let child = self.open_child_dir(name)?;
            for child_name in child.read_names()? {
                child.remove_entry_recursive(&child_name)?;
            }
            self.unlink(name, true)
        } else {
            self.unlink(name, false)
        }
    }

    /// Give every descendant of this directory the requested owner and group.
    pub(super) fn chown_tree(&self, uid: u32, gid: u32) -> io::Result<()> {
        for name in self.read_names()? {
            let stat = self.fstatat(&name)?;
            if stat.st_uid != uid || stat.st_gid != gid {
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
            if is_directory(&stat) {
                let child = self.open_child_dir(&name)?;
                child.chown_tree(uid, gid)?;
            }
        }
        Ok(())
    }

    fn open_child_dir(&self, name: &OsStr) -> io::Result<Self> {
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

    fn fstatat(&self, name: &OsStr) -> io::Result<libc::stat> {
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
        Ok(stat)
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

fn is_directory(stat: &libc::stat) -> bool {
    (stat.st_mode & libc::S_IFMT) == libc::S_IFDIR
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
