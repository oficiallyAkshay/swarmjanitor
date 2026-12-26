//! The system allocator in its space-saving mode. macOS reads `MallocSpaceEfficient` once, when the program starts, so
//! the only way to switch it on is to start the same program again with the variable set. `exec` keeps the process id,
//! the open files and the lock's holder, so the supervisor sees one process. Only the allocator's choice of pages
//! changes: the same calls are made.

use std::ffi::{c_char, c_int, CString, OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

extern "C" {
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn unsetenv(name: *const c_char) -> c_int;
    fn execv(path: *const c_char, argv: *const *const c_char) -> c_int;
}

/// The variable of the system allocator that this module sets.
pub const VAR: &str = "MallocSpaceEfficient";

/// True when the mode is not chosen yet: any value, even `0`, is the caller's own choice and stays.
pub fn wanted(current: Option<&OsStr>) -> bool {
    current.is_none()
}

/// Starts this program again with the same arguments and the space-saving mode on. It returns only when it could not:
/// the mode is already chosen, or the program cannot name itself, or the system refused. Then the program goes on as it is.
pub fn reexec(args: &[OsString]) {
    if !wanted(std::env::var_os(VAR).as_deref()) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Ok(path) = CString::new(exe.as_os_str().as_bytes()) else {
        return;
    };
    let Ok(argv) = std::iter::once(Ok(path.clone()))
        .chain(args.iter().map(|a| CString::new(a.as_bytes())))
        .collect::<Result<Vec<_>, _>>()
    else {
        return;
    };
    let mut ptrs: Vec<*const c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // SAFETY: both strings are NUL-ended and live for the call; `setenv` copies them.
    if unsafe { setenv(c"MallocSpaceEfficient".as_ptr(), c"1".as_ptr(), 1) } != 0 {
        return;
    }
    // SAFETY: `path` and every entry of `ptrs` are NUL-ended strings that live for the call, and `ptrs` ends in a null
    // pointer. On success `execv` does not return; on failure nothing changed but the variable, put back below.
    unsafe { execv(path.as_ptr(), ptrs.as_ptr()) };
    // SAFETY: the name is a NUL-ended string that lives for the call.
    unsafe { unsetenv(c"MallocSpaceEfficient".as_ptr()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_is_asked_for_only_when_nobody_chose() {
        assert!(wanted(None));
        assert!(!wanted(Some(OsStr::new("1"))));
        assert!(!wanted(Some(OsStr::new("0"))));
        assert!(!wanted(Some(OsStr::new(""))));
    }
}
