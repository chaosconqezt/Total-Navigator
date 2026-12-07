#![allow(unsafe_code)]
//! Чувствительность регистра имён в конкретном каталоге — по API места назначения,
//! а не по типу ОС (`FM-105`).
//!
//! Где API не отвечает (macOS, сеть, экзотические ФС), честный `Unknown`:
//! preview не обещает отсутствия коллизий, применение защищено no-replace.
//! Модуль выделен из-за точечного `allow(unsafe_code)`: на Linux это `ioctl`
//! через rustix, на Windows — `GetFileInformationByHandleEx`; в остальном
//! проекте `unsafe` запрещён (прецедент — `tn-platform::disk`/`time`).

use crate::massrename::CaseSensitivity;
use std::path::Path;

/// Спросить каталог `dir` о правиле сравнения имён.
pub fn probe(dir: &Path) -> CaseSensitivity {
    platform_probe(dir)
}

#[cfg(windows)]
fn platform_probe(dir: &Path) -> CaseSensitivity {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_CASE_SENSITIVE_INFO, FileCaseSensitiveInfo, GetFileInformationByHandleEx,
    };
    let Ok(file) = std::fs::File::open(dir) else {
        return CaseSensitivity::Unknown;
    };
    let mut info = FILE_CASE_SENSITIVE_INFO { Flags: 0 };
    // SAFETY: `info` живёт весь вызов, размер буфера — по типу структуры;
    // ручка принадлежит `file` и не закрывается до возврата.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileCaseSensitiveInfo,
            &mut info as *mut FILE_CASE_SENSITIVE_INFO as *mut std::ffi::c_void,
            std::mem::size_of::<FILE_CASE_SENSITIVE_INFO>() as u32,
        )
    };
    if ok == 0 {
        return CaseSensitivity::Unknown;
    }
    from_windows_flags(info.Flags)
}

/// `FILE_CASE_SENSITIVE` (0x0001): каталог чувствителен к регистру.
#[cfg(windows)]
fn from_windows_flags(flags: u32) -> CaseSensitivity {
    if flags & 0x0000_0001 != 0 {
        CaseSensitivity::Sensitive
    } else {
        CaseSensitivity::Insensitive
    }
}

#[cfg(target_os = "linux")]
fn platform_probe(dir: &Path) -> CaseSensitivity {
    use std::os::fd::AsFd as _;
    let Ok(file) = std::fs::File::open(dir) else {
        return CaseSensitivity::Unknown;
    };
    // SAFETY: `FS_IOC_GETFLAGS` — getter: ядро пишет `long` туда, куда указывает
    // `Getter` rustix внутри вызова; операнд — наш `u64`, живёт до возврата.
    let flags = unsafe {
        rustix::ioctl::ioctl(
            file.as_fd(),
            rustix::ioctl::Getter::<FS_IOC_GETFLAGS, u64>::new(),
        )
    };
    match flags {
        Ok(flags) => from_fsflags(flags),
        Err(_) => CaseSensitivity::Unknown,
    }
}

/// `FS_IOC_GETFLAGS` = `_IOR('f', 1, long)`; размер в опкоде — размер `long`.
#[cfg(target_os = "linux")]
const FS_IOC_GETFLAGS: rustix::ioctl::Opcode = if cfg!(target_pointer_width = "64") {
    0x8008_6601
} else {
    0x8004_6601
};

/// `FS_CASEFOLD_FL` (`<linux/fs.h>`): у каталога включён casefold (ext4/f2fs).
#[cfg(target_os = "linux")]
const FS_CASEFOLD_FL: u64 = 0x0200_0000;

#[cfg(target_os = "linux")]
fn from_fsflags(flags: u64) -> CaseSensitivity {
    if flags & FS_CASEFOLD_FL != 0 {
        CaseSensitivity::Insensitive
    } else {
        CaseSensitivity::Sensitive
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn platform_probe(_dir: &Path) -> CaseSensitivity {
    CaseSensitivity::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_flags_map_to_sensitivity() {
        assert_eq!(from_windows_flags(0), CaseSensitivity::Insensitive);
        assert_eq!(from_windows_flags(0x0000_0001), CaseSensitivity::Sensitive);
        assert_eq!(from_windows_flags(0x0000_0003), CaseSensitivity::Sensitive);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fsflags_map_to_sensitivity() {
        assert_eq!(from_fsflags(0), CaseSensitivity::Sensitive);
        assert_eq!(from_fsflags(FS_CASEFOLD_FL), CaseSensitivity::Insensitive);
        assert_eq!(
            from_fsflags(0x0001 | FS_CASEFOLD_FL),
            CaseSensitivity::Insensitive
        );
    }
}
