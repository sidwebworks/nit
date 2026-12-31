//! The OS's record of file events, read back: what changed under a folder since a moment nit
//! noted ([`Mark`]), nit running or not. macOS keeps one record a volume (`FSEvents`); elsewhere
//! there is none to read, and the checkout is read whole after a restart, as before.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Events past this many after a mark aren't read back: reading them would take longer than
/// git's own look at the checkout (a million take 150 ms; the whole system's events count, about
/// 120,000 an hour on a quiet machine).
#[cfg(target_os = "macos")]
const MOST_BEHIND: u64 = 600_000;

/// A moment in a volume's file events: an event's number, and which record of the volume's it is
/// in (a record that is started again numbers its events again).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub id: u64,
    pub record: [u8; 16],
}

#[cfg(target_os = "macos")]
pub(crate) use mac::{now, since};

/// No record to read here.
#[cfg(not(target_os = "macos"))]
pub(crate) fn now(_: &Path) -> Option<Mark> {
    None
}

/// No record to read here.
#[cfg(not(target_os = "macos"))]
pub(crate) fn since(_: &Path, _: Mark, _: Duration, _: usize) -> Option<BTreeSet<PathBuf>> {
    None
}

#[cfg(target_os = "macos")]
#[expect(unsafe_code)]
mod mac {
    use std::ffi::{c_char, c_void, CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::ptr::NonNull;
    use std::sync::{Arc, Condvar, Mutex, PoisonError};

    use objc2_core_foundation as cf;
    use objc2_core_services as fs;

    use super::{BTreeSet, Duration, Mark, Path, PathBuf, MOST_BEHIND};

    /// Events that say others were lost or can't be told apart: what changed isn't known.
    const LOST: u32 = fs::kFSEventStreamEventFlagMustScanSubDirs
        | fs::kFSEventStreamEventFlagUserDropped
        | fs::kFSEventStreamEventFlagKernelDropped
        | fs::kFSEventStreamEventFlagEventIdsWrapped
        | fs::kFSEventStreamEventFlagRootChanged
        | fs::kFSEventStreamEventFlagMount
        | fs::kFSEventStreamEventFlagUnmount;

    /// The record of the volume `root` is on.
    fn record_of(root: &Path) -> Option<[u8; 16]> {
        let device = libc::dev_t::try_from(std::fs::metadata(root).ok()?.dev()).ok()?;
        // SAFETY: takes a device number and returns an owned object, or none for a volume
        // without a record (a network share, a volume that doesn't keep one).
        let uuid = unsafe { fs::FSEventsCopyUUIDForDevice(device) }?;
        let b = uuid.uuid_bytes();
        Some([
            b.byte0, b.byte1, b.byte2, b.byte3, b.byte4, b.byte5, b.byte6, b.byte7, b.byte8,
            b.byte9, b.byte10, b.byte11, b.byte12, b.byte13, b.byte14, b.byte15,
        ])
    }

    /// Now, in the record of the volume `root` is on. `None` when the volume keeps none.
    pub(crate) fn now(root: &Path) -> Option<Mark> {
        let record = record_of(root)?;
        // SAFETY: no arguments; reads the system's last event number.
        let id = unsafe { fs::FSEventsGetCurrentEventId() };
        Some(Mark { id, record })
    }

    #[derive(Default)]
    struct Heard {
        paths: BTreeSet<PathBuf>,
        /// The most paths wanted: past them, reading stops.
        most: usize,
        lost: bool,
        /// The record is read up to when it was asked for.
        done: bool,
    }

    #[derive(Default)]
    struct Replay {
        heard: Mutex<Heard>,
        done: Condvar,
    }

    /// Each path changed under `root` since `mark`, as the record has them. `None` when that
    /// can't be known, or isn't worth it: another record, events lost, more than `most` paths,
    /// too many events since, or not read in `wait` (a busy disk). The caller reads the checkout
    /// whole then.
    pub(crate) fn since(
        root: &Path,
        mark: Mark,
        wait: Duration,
        most: usize,
    ) -> Option<BTreeSet<PathBuf>> {
        if record_of(root)? != mark.record {
            return None;
        }
        // SAFETY: as in `now`.
        let last = unsafe { fs::FSEventsGetCurrentEventId() };
        if mark.id > last || last - mark.id > MOST_BEHIND {
            return None;
        }
        let replay = Arc::new(Replay {
            heard: Mutex::new(Heard {
                most,
                ..Heard::default()
            }),
            done: Condvar::new(),
        });
        let mut context = fs::FSEventStreamContext {
            version: 0,
            // Given back by `release` once the stream is gone, after its last call.
            info: Arc::into_raw(Arc::clone(&replay)).cast_mut().cast(),
            retain: None,
            release: Some(release),
            copyDescription: None,
        };
        let paths = cf::CFArray::from_retained_objects(&[cf::CFString::from_str(root.to_str()?)]);
        // SAFETY: the callback reads only what FSEvents documents it passes; the context is
        // copied, and its info lives until `release`.
        let stream = unsafe {
            fs::FSEventStreamCreate(
                None,
                Some(heard),
                &raw mut context,
                paths.as_opaque(),
                mark.id,
                0.0,
                fs::kFSEventStreamCreateFlagFileEvents | fs::kFSEventStreamCreateFlagNoDefer,
            )
        };
        if stream.is_null() {
            // SAFETY: no stream took the context's info: it is still ours to give back.
            unsafe { release(context.info) };
            return None;
        }
        let queue = dispatch2::DispatchQueue::new("nit.history", None);
        // SAFETY: `stream` was just made, and is let go of only below.
        let started = unsafe {
            fs::FSEventStreamSetDispatchQueue(stream, Some(&queue));
            fs::FSEventStreamStart(stream)
        };
        let heard = started.then(|| {
            let heard = replay.heard.lock().unwrap_or_else(PoisonError::into_inner);
            let (mut heard, _) = replay
                .done
                .wait_timeout_while(heard, wait, |h| !h.done)
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *heard)
        });
        // SAFETY: stopped, the stream calls back no more; released, it is gone.
        unsafe {
            if started {
                fs::FSEventStreamStop(stream);
            }
            fs::FSEventStreamInvalidate(stream);
            fs::FSEventStreamRelease(stream);
        }
        heard.filter(|h| h.done && !h.lost).map(|h| h.paths)
    }

    /// Takes in the events `FSEvents` passes: each path up to the end of the record.
    unsafe extern "C-unwind" fn heard(
        _stream: fs::ConstFSEventStreamRef,
        info: *mut c_void,
        count: usize,
        paths: NonNull<c_void>,
        flags: NonNull<fs::FSEventStreamEventFlags>,
        _ids: NonNull<fs::FSEventStreamEventId>,
    ) {
        // Never unwind into FSEvents.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `info` is the `Replay` the stream was made with, alive until `release`;
            // `paths` and `flags` hold `count` entries each, paths as C strings.
            let replay = unsafe { &*info.cast::<Replay>() };
            let paths = paths.as_ptr().cast::<*const c_char>();
            let mut heard = replay.heard.lock().unwrap_or_else(PoisonError::into_inner);
            for i in 0..count {
                if heard.done {
                    // Events since it was asked for: the watch hears those.
                    break;
                }
                let flag = unsafe { *flags.as_ptr().add(i) };
                if flag & fs::kFSEventStreamEventFlagHistoryDone != 0 {
                    heard.done = true;
                    replay.done.notify_all();
                    break;
                }
                heard.lost |= flag & LOST != 0;
                let path = unsafe { CStr::from_ptr(*paths.add(i)) };
                heard
                    .paths
                    .insert(PathBuf::from(OsStr::from_bytes(path.to_bytes())));
                if heard.lost || heard.paths.len() > heard.most {
                    // Read whole either way: no need to read on.
                    heard.lost = true;
                    heard.done = true;
                    replay.done.notify_all();
                    break;
                }
            }
        }));
    }

    /// Gives back the stream's hold on its `Replay`.
    unsafe extern "C-unwind" fn release(info: *const c_void) {
        // SAFETY: made by `Arc::into_raw` in `since`, given back once.
        drop(unsafe { Arc::from_raw(info.cast::<Replay>()) });
    }
}
