#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileSizeEx, GetFileTime, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Bir yolun `(boyut, FILETIME)` çiftini oku. Cloud dosyaları (offline)
/// için `None` döner.
pub fn read(path: &str) -> Option<(u64, i64)> {
    let w = wide(path);
    let h = unsafe {
        CreateFileW(
            w.as_ptr(), FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null_mut(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE { return None; }
    let mut size: i64 = 0;
    let mut ft = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        GetFileSizeEx(h, &mut size)
            & GetFileTime(h, std::ptr::null_mut(), std::ptr::null_mut(), &mut ft)
    };
    unsafe { windows_sys::Win32::Foundation::CloseHandle(h); }
    if ok == 0 { return None; }
    let mtime = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
    Some((size as u64, mtime))
}