#![cfg(windows)]
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

pub const MAX_FRAME: usize = 64 * 1024 * 1024;
const ERROR_PIPE_CONNECTED: i32 = 535;

fn wide(s: &str) -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() }

pub fn connect(path: &str) -> io::Result<File> {
    let name = wide(path);
    let h = unsafe {
        CreateFileW(name.as_ptr(), GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null_mut(),
            OPEN_EXISTING, 0, std::ptr::null_mut())
    };
    if h == INVALID_HANDLE_VALUE { return Err(io::Error::last_os_error()); }
    Ok(unsafe { File::from_raw_handle(h as RawHandle) })
}

/// Sunucu: bir örnek oluştur, bir istemci bağlanana kadar bekle.
/// DACL herkese tam erişim verir → normal kullanıcı da bağlanabilir.
pub fn listen_once(path: &str) -> io::Result<File> {
    use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    let name = wide(path);

    // SDDL: "D:(A;;GA;;;WD)" = Everyone (WD) için Generic All (GA)
    let sddl: Vec<u16> = "D:(A;;GA;;;WD)\0".encode_utf16().collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1, // SDDL_REVISION_1
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };

    let h = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            &sa,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let ok = unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) };
    if ok == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_PIPE_CONNECTED) {
            unsafe { CloseHandle(h); }
            return Err(e);
        }
    }
    Ok(unsafe { File::from_raw_handle(h as RawHandle) })
}

pub fn write_frame(f: &mut File, p: &[u8]) -> io::Result<()> {
    if p.len() > MAX_FRAME { return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame too large")); }
    f.write_all(&(p.len() as u32).to_le_bytes())?;
    f.write_all(p)?;
    f.flush()
}

pub fn read_frame(f: &mut File) -> io::Result<Vec<u8>> {
    let mut len = [0u8; 4]; f.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n > MAX_FRAME { return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large")); }
    let mut buf = vec![0u8; n]; f.read_exact(&mut buf)?;
    Ok(buf)
}