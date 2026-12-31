//! Copying files with the filesystem's clone support when it has it (APFS `clonefile` on macOS,
//! `FICLONE` on Linux), else an ordinary copy. Cloning shares blocks copy-on-write: an update or
//! snapshot copy of a large file costs metadata only.

use std::path::Path;

/// Copies `from` to `to`, replacing `to`, like [`std::fs::copy`]. Returns the bytes copied.
///
/// # Errors
/// When the file can't be read or written.
pub fn copy(from: &Path, to: &Path) -> std::io::Result<u64> {
    if to.exists() {
        let _ = std::fs::remove_file(to);
    }
    #[cfg(target_os = "macos")]
    if let Some(bytes) = mac::clone(from, to) {
        return Ok(bytes);
    }
    #[cfg(target_os = "linux")]
    if let Some(bytes) = linux::clone(from, to) {
        return Ok(bytes);
    }
    std::fs::copy(from, to)
}

/// The bytes of `path`, for a clone that succeeded.
fn size(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    extern "C" {
        fn clonefile(src: *const std::ffi::c_char, dst: *const std::ffi::c_char, flags: u32)
            -> i32;
    }

    #[expect(unsafe_code)]
    pub(super) fn clone(from: &Path, to: &Path) -> Option<u64> {
        let src = CString::new(from.as_os_str().as_bytes()).ok()?;
        let dst = CString::new(to.as_os_str().as_bytes()).ok()?;
        // SAFETY: both strings are valid C strings for the call; a failed clone leaves nothing
        // useful at `dst` and falls back to an ordinary copy.
        let made = unsafe { clonefile(src.as_ptr(), dst.as_ptr(), 0) };
        if made == 0 {
            Some(super::size(to)?)
        } else {
            let _ = std::fs::remove_file(to);
            None
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    /// `FICLONE` from `<linux/fs.h>`: `_IOW(0x94, 9, int)`.
    const FICLONE: std::ffi::c_ulong = 0x4004_9409;

    #[expect(unsafe_code)]
    extern "C" {
        fn ioctl(fd: std::ffi::c_int, request: std::ffi::c_ulong, ...) -> std::ffi::c_int;
    }

    #[expect(unsafe_code)]
    pub(super) fn clone(from: &Path, to: &Path) -> Option<u64> {
        let src = std::fs::File::open(from).ok()?;
        let dst = std::fs::File::create(to).ok()?;
        // SAFETY: both descriptors are open for the call; FICLONE takes the source fd as its
        // only variadic argument and returns 0 on success.
        let made = unsafe { ioctl(dst.as_raw_fd(), FICLONE, src.as_raw_fd()) };
        if made == 0 {
            Some(super::size(to)?)
        } else {
            let _ = std::fs::remove_file(to);
            None
        }
    }
}
