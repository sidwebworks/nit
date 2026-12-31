//! Asking the OS to run a thread's work gently: lower scheduling priority and throttled disk I/O.
//! Used for cache writers and other work nobody is waiting on, so a review stays responsive and
//! a laptop stays on battery longer.

/// Marks the calling thread as background work: utility quality of service and throttled disk I/O on macOS,
/// idle I/O priority on Linux. Call only on threads doing speculative or cache-filling work whose
/// latency nobody is waiting on.
pub fn set_thread_background() {
    #[cfg(target_os = "macos")]
    mac::set();
    #[cfg(target_os = "linux")]
    linux::set();
}

#[cfg(target_os = "macos")]
mod mac {
    extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
        fn setiopolicy_np(iotype: i32, scope: i32, policy: i32) -> i32;
    }

    /// `QOS_CLASS_UTILITY` from `<sys/qos.h>`.
    const QOS_CLASS_UTILITY: u32 = 0x11;
    /// `IOPOL_TYPE_DISK`, `IOPOL_SCOPE_THREAD`, `IOPOL_THROTTLED` from `<sys/resource.h>`.
    const IOPOL_TYPE_DISK: i32 = 0;
    const IOPOL_SCOPE_THREAD: i32 = 1;
    const IOPOL_THROTTLED: i32 = 3;

    #[expect(unsafe_code)]
    pub(super) fn set() {
        // SAFETY: both calls apply to the calling thread and have no pointers or preconditions.
        unsafe {
            let _ = pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0);
            let _ = setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_THREAD, IOPOL_THROTTLED);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    #[expect(unsafe_code)]
    pub(super) fn set() {
        // SAFETY: ioprio_set(2) takes plain integers; IOPRIO_WHO_PROCESS = 1, who = 0 is the
        // calling thread (per-thread wherever per-thread I/O accounting is available), and
        // IOPRIO_CLASS_IDLE = 3 shifted into the class field (bits 13..15).
        unsafe {
            let _ = libc::syscall(libc::SYS_ioprio_set, 1, 0, 3 << 13);
        }
    }
}
