//! Reads two text columns from a board's SQLite file through the system's own `libsqlite3`, loaded when the first
//! board is read (`dlopen`), so the crate adds no dependency and the engine holds the library only while it reads.
//! The file is opened read only. A missing library, file or table is an error; the caller then keeps every item.

use std::ffi::{c_char, c_int, c_void, CStr, CString};

extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

const RTLD_NOW: c_int = 2;
const SQLITE_OPEN_READONLY: c_int = 1;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;

#[cfg(target_os = "macos")]
const LIB: &str = "/usr/lib/libsqlite3.dylib";
#[cfg(not(target_os = "macos"))]
const LIB: &str = "libsqlite3.so.0";

type Open = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type Prepare = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    c_int,
    *mut *mut c_void,
    *mut *const c_char,
) -> c_int;
type Step = unsafe extern "C" fn(*mut c_void) -> c_int;
type Text = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;
type Close = unsafe extern "C" fn(*mut c_void) -> c_int;

struct Lib {
    handle: *mut c_void,
}

impl Lib {
    fn sym<T: Copy>(&self, name: &str) -> Result<T, String> {
        let c = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: `handle` is a live library handle and `c` a valid C string.
        let p = unsafe { dlsym(self.handle, c.as_ptr()) };
        if p.is_null() {
            return Err(format!("libsqlite3 has no {name}"));
        }
        // SAFETY: the symbol has the C signature the caller names in `T`, a function pointer of pointer size.
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        // SAFETY: closes the handle `dlopen` gave; nothing uses it after.
        unsafe { dlclose(self.handle) };
    }
}

/// Runs `sql` on the file and returns its rows as two text columns (a null column is empty).
pub fn read_pairs(db: &str, sql: &str) -> Result<Vec<(String, String)>, String> {
    let mut rows = Vec::new();
    for_each_pair(db, &[sql], |a, b| rows.push((a.to_string(), b.to_string())))?;
    Ok(rows)
}

/// Opens the file once and runs each query of `queries` in turn, handing each row's two text columns (a null column
/// is empty) to `each` as borrowed text, so the caller keeps only what it needs. The query before the last one that
/// fails stops the read with an error; `Err` carries which step failed. The connection keeps a page cache of about
/// 64 KB and no memory map, so a large file is read through a small window.
pub fn for_each_pair(
    db: &str,
    queries: &[&str],
    mut each: impl FnMut(&str, &str),
) -> Result<(), String> {
    for sql in queries {
        read_one(db, sql, &mut each)?;
    }
    Ok(())
}

fn read_one(db: &str, sql: &str, each: &mut dyn FnMut(&str, &str)) -> Result<(), String> {
    let lib_name = CString::new(LIB).map_err(|e| e.to_string())?;
    // SAFETY: a valid C string and a plain flag.
    let handle = unsafe { dlopen(lib_name.as_ptr(), RTLD_NOW) };
    if handle.is_null() {
        return Err("no sqlite library".into());
    }
    let lib = Lib { handle };
    let open: Open = lib.sym("sqlite3_open_v2")?;
    let prepare: Prepare = lib.sym("sqlite3_prepare_v2")?;
    let step: Step = lib.sym("sqlite3_step")?;
    let text: Text = lib.sym("sqlite3_column_text")?;
    let finalize: Close = lib.sym("sqlite3_finalize")?;
    let close: Close = lib.sym("sqlite3_close")?;
    let path = CString::new(db).map_err(|e| e.to_string())?;
    let sql = CString::new(sql).map_err(|e| e.to_string())?;
    let mut conn: *mut c_void = std::ptr::null_mut();
    // SAFETY: valid C strings; `conn` receives the connection, which is closed below on every path.
    let rc = unsafe {
        open(
            path.as_ptr(),
            &mut conn,
            SQLITE_OPEN_READONLY,
            std::ptr::null(),
        )
    };
    if rc != 0 {
        // SAFETY: a failed open may still hand back a connection to release.
        unsafe { close(conn) };
        return Err("the board records file cannot be opened".into());
    }
    // A small page cache and no memory map: the default cache holds about 2 MB for a file this large.
    for pragma in ["PRAGMA cache_size=-64", "PRAGMA mmap_size=0"] {
        let c = CString::new(pragma).map_err(|e| e.to_string())?;
        let mut p: *mut c_void = std::ptr::null_mut();
        // SAFETY: `conn` is open; `c` is a valid C string. A refused pragma is ignored: the defaults still read.
        unsafe {
            if prepare(conn, c.as_ptr(), -1, &mut p, std::ptr::null_mut()) == 0 {
                step(p);
                finalize(p);
            }
        }
    }
    let mut stmt: *mut c_void = std::ptr::null_mut();
    // SAFETY: `conn` is open; `sql` is a valid C string; -1 means it is NUL ended.
    let rc = unsafe { prepare(conn, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) };
    if rc != 0 {
        // SAFETY: `conn` is open.
        unsafe { close(conn) };
        return Err("the board records cannot be read".into());
    }
    let cell = |i: c_int| -> std::borrow::Cow<'static, str> {
        // SAFETY: `stmt` holds a current row; the text pointer is valid until the next step.
        let p = unsafe { text(stmt, i) };
        if p.is_null() {
            return "".into();
        }
        // SAFETY: SQLite gives a NUL ended string, valid until the next step; the copy below lives no longer.
        let bytes = unsafe { CStr::from_ptr(p) }.to_bytes();
        match std::str::from_utf8(bytes) {
            // SAFETY: the borrow is used inside this loop turn only, before the next step.
            Ok(t) => std::borrow::Cow::Borrowed(unsafe { &*(t as *const str) }),
            Err(_) => String::from_utf8_lossy(bytes).into_owned().into(),
        }
    };
    let mut result = Ok(());
    loop {
        // SAFETY: `stmt` is a live statement.
        match unsafe { step(stmt) } {
            SQLITE_ROW => each(&cell(0), &cell(1)),
            SQLITE_DONE => break,
            _ => {
                result = Err("the board records cannot be read".to_string());
                break;
            }
        }
    }
    // SAFETY: each handle is released once, statement first.
    unsafe {
        finalize(stmt);
        close(conn);
    }
    result
}
