//! Giving freed memory back to the system, and letting go of caches when the system is short.
//!
//! A review's caches are built, read and dropped through the day; the allocator keeps the pages it
//! got from the system for reuse, so a peak stays resident after the review that made it closes.
//! After a review closes, ask the allocator to return what it holds idle: macOS's zone pressure
//! relief and glibc's `malloc_trim` both do that without touching live allocations. When the
//! system reports memory pressure, the big global caches are dropped as well.

/// Asks the allocator to return unused pages to the system. A no-op where there is no call for it.
pub fn release_pages() {
    #[cfg(target_os = "macos")]
    mac::release();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    gnu::release();
}

/// Drops the big caches kept in memory and asks the allocator for freed pages back.
pub fn under_pressure() {
    nit_core::clear_facts();
    nit_code::pixeldiff::clear();
    nit_repo::clear_caches();
    release_pages();
}

/// Starts watching the system's memory pressure: when it warns or is critical, caches are dropped.
pub fn watch_pressure() {
    #[cfg(target_os = "macos")]
    mac::watch();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    gnu::watch();
}

#[cfg(target_os = "macos")]
mod mac {
    use dispatch2::{DispatchObject, DispatchSource};
    use std::ffi::c_void;
    use std::ptr;

    extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
    }

    #[expect(unsafe_code)]
    pub(super) fn release() {
        // SAFETY: a null zone names the process's default malloc zone, as malloc(3) documents;
        // a goal of zero asks for as much relief as the zone can provide without faulting.
        unsafe {
            let _ = malloc_zone_pressure_relief(ptr::null_mut(), 0);
        }
    }

    /// `DISPATCH_MEMORYPRESSURE_WARN | DISPATCH_MEMORYPRESSURE_CRITICAL`, from `<dispatch/source.h>`.
    const PRESSURE_LEVELS: usize = 0x02 | 0x04;

    extern "C" fn woken(_: *mut c_void) {
        super::under_pressure();
    }

    pub(super) fn watch() {
        // The source lives on this thread for the life of the process, and the default target
        // queue calls `woken` whenever the system's memory pressure changes.
        let _ = std::thread::Builder::new()
            .name("nit-pressure".into())
            .spawn(|| {
                #[expect(unsafe_code)]
                let source = unsafe {
                    // SAFETY: libdispatch's exported type descriptor for memory-pressure sources;
                    // the handle is unused for this kind of source, and the mask names the
                    // levels to hear of. With no level libdispatch makes no source at all.
                    let kind =
                        ptr::addr_of!(dispatch2::_dispatch_source_type_memorypressure).cast_mut();
                    DispatchSource::new(kind, 0, PRESSURE_LEVELS, None)
                };
                source.set_event_handler_f(woken);
                source.activate();
                loop {
                    std::thread::park();
                }
            });
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod gnu {
    use std::time::Duration;

    extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }

    #[expect(unsafe_code)]
    pub(super) fn release() {
        // SAFETY: malloc_trim takes the padding to leave at the top of the heap; zero releases all
        // it can, and it is safe to call whether or not the allocator is glibc's.
        unsafe {
            let _ = malloc_trim(0);
        }
    }

    /// Looks at Linux's memory pressure stall information every 30 seconds; when tasks are stalling
    /// on memory more than a fifth of the time, the caches are dropped.
    pub(super) fn watch() {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        tokio::spawn(async {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            loop {
                tick.tick().await;
                let Ok(text) = tokio::fs::read_to_string("/proc/pressure/memory").await else {
                    continue;
                };
                let avg10 = text
                    .lines()
                    .find_map(|line| {
                        let rest = line.strip_prefix("some ")?;
                        rest.split_whitespace()
                            .find_map(|word| word.strip_prefix("avg10=")?.parse::<f32>().ok())
                    })
                    .unwrap_or(0.0);
                if avg10 > 20.0 {
                    super::under_pressure();
                }
            }
        });
    }
}
