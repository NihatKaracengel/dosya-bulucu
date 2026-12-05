#![cfg(windows)]

use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, LUID};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn enable_manage_volume_privilege() -> std::io::Result<()> {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let name: Vec<u16> = "SeManageVolumePrivilege\0".encode_utf16().collect();
        let mut luid: LUID = std::mem::zeroed();
        if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) == 0 {
            let e = std::io::Error::last_os_error();
            CloseHandle(token);
            return Err(e);
        }
        let mut tp: TOKEN_PRIVILEGES = std::mem::zeroed();
        tp.PrivilegeCount = 1;
        tp.Privileges[0].Luid = luid;
        tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        let ok = AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
        let err = std::io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 { return Err(err); }
        // AdjustTokenPrivileges başarılı olsa da ayrıcalık verilmemiş olabilir:
        if err.raw_os_error() == Some(1300) { // ERROR_NOT_ALL_ASSIGNED
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,
                "SeManageVolumePrivilege atanamadı; yönetici olarak çalıştırın"));
        }
        Ok(())
    }
}


use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;


use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

const FSCTL_ENUM_USN_DATA: u32 = 0x0009_00B3;
const ERROR_HANDLE_EOF: i32 = 38;

#[repr(C)]
struct MftEnumDataV0 {
    start_frn: u64,
    low_usn: i64,
    high_usn: i64,
}

pub struct RawEntry {
    pub frn: u64,
    pub parent_frn: u64,
    pub attribs: u32,
    pub name: String,
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Bir NTFS hacminin tüm MFT kayıtlarını USN_ENUM ile listele.
/// `volume` = "C:". Yönetici hakkı gerektirir.
pub fn enumerate_volume(volume: &str) -> io::Result<Vec<RawEntry>> {
    enable_manage_volume_privilege()?;   // ← EKLE
    let path = format!(r"\\.\{volume}");
    let w = wide(&path);
    let h = unsafe {
        CreateFileW(
            w.as_ptr(), GENERIC_READ | GENERIC_WRITE,   // ← değiştir
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null_mut(), OPEN_EXISTING, 0, std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE { return Err(io::Error::last_os_error()); }

    let mut enum_data = MftEnumDataV0 {
        start_frn: 0, low_usn: 0, high_usn: i64::MAX,
    };
    let mut buf = vec![0u8; 1 << 20];
    let mut out = Vec::new();

    loop {
        let mut bytes: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                h, FSCTL_ENUM_USN_DATA,
                &mut enum_data as *mut _ as *mut _, std::mem::size_of::<MftEnumDataV0>() as u32,
                buf.as_mut_ptr() as *mut _, buf.len() as u32,
                &mut bytes, std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_HANDLE_EOF) { break; }
            unsafe { CloseHandle(h); }
            return Err(e);
        }
        if bytes < 8 { break; }
        let next_frn = u64::from_ne_bytes(buf[..8].try_into().unwrap());
        enum_data.start_frn = next_frn;
        let mut off = 8usize;
        while off + 4 <= bytes as usize {
            let rec_len = u32::from_ne_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
            if rec_len == 0 || off + rec_len > bytes as usize { break; }
            if let Some(e) = parse_record(&buf[off..off + rec_len]) { out.push(e); }
            off += rec_len;
        }
        if next_frn == 0 { break; }
    }
    unsafe { CloseHandle(h); }
    Ok(out)
}

fn parse_record(buf: &[u8]) -> Option<RawEntry> {
    if buf.len() < 60 { return None; }
    let major = u16::from_ne_bytes(buf[4..6].try_into().unwrap());
    if major != 2 { return None; }   // V2 = 64-bit FRN
    let frn = u64::from_ne_bytes(buf[8..16].try_into().ok()?);
    let parent_frn = u64::from_ne_bytes(buf[16..24].try_into().ok()?);
    let attribs = u32::from_ne_bytes(buf[52..56].try_into().ok()?);
    let name_len = u16::from_ne_bytes(buf[56..58].try_into().ok()?) as usize;
    let name_off = u16::from_ne_bytes(buf[58..60].try_into().ok()?) as usize;
    if name_off + name_len > buf.len() || name_len % 2 != 0 { return None; }
    let units: Vec<u16> = buf[name_off..name_off + name_len]
        .chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
    Some(RawEntry { frn, parent_frn, attribs,
                    name: String::from_utf16_lossy(&units) })
}

/// Sabit sürücüleri "C:", "D:" olarak listele.
pub fn fixed_drive_roots() -> Vec<String> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDriveStringsW,
    };

    const DRIVE_FIXED: u32 = 3;   // ← burada, kullanıldığı yere yakın

    let mut buf = vec![0u16; 512];
    let len = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) };
    if len == 0 { return Vec::new(); }

    let mut out = Vec::new();
    let mut i = 0;
    while i < len as usize {
        let start = i;
        while i < len as usize && buf[i] != 0 { i += 1; }
        if i > start {
            let s = String::from_utf16_lossy(&buf[start..i]);  // "C:\"
            let s = s.trim_end_matches('\\').to_string();      // "C:"
            let w = wide(&format!("{s}\\"));                   // "C:\" (nul eklenir)

            // GetDriveTypeW bir u32 döner:
            //   0 bilinmiyor · 1 çıkarılabilir · 2 sabit · 3 sabit · 4 ağ · 5 cd ...
            // Biz sadece 3 (sabit disk) olanları istiyoruz.
            if unsafe { GetDriveTypeW(w.as_ptr()) } == DRIVE_FIXED {
                out.push(s);   // "C:" olarak sakla
            }
        }
        i += 1;
    }
    out
}