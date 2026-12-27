//! Keeps the program small while it runs.

/// Gives large pieces of memory back as soon as they are free.
///
/// The allocator of glibc keeps them instead, separately for every thread. Threads that decode
/// pictures sat on more than 100 MB of them. Windows and macOS need no such hint.
pub fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::ffi::c_int;

        const M_MMAP_THRESHOLD: c_int = -3;
        const LARGE: c_int = 256 * 1024;

        unsafe extern "C" {
            fn mallopt(what: c_int, value: c_int) -> c_int;
        }

        // SAFETY: this only sets a number inside the allocator, before any other thread runs.
        unsafe { mallopt(M_MMAP_THRESHOLD, LARGE) };
    }
}

/// Hands back what was only needed for a moment. Call it while nothing moves.
///
/// Nearly all of that belongs to the driver of the graphics card. The first time a program runs,
/// the driver translates its shaders and then sits on up to 70 MB, and a few dozen are left of
/// every start. On Windows, all pages leave the memory of the program. Those it still uses come
/// back by themselves as soon as they are touched, without the disk, and that is a small part.
pub fn tidy_up() {
    #[cfg(windows)]
    {
        use std::ffi::c_void;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn SetProcessWorkingSetSize(process: *mut c_void, least: usize, most: usize) -> i32;
        }

        // SAFETY: this pair of numbers is what Windows documents for it, and nothing changes but
        // where the pages are.
        unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(keep: usize) -> std::ffi::c_int;
        }

        // SAFETY: only gives back what is free already.
        unsafe { malloc_trim(0) };
    }
}
