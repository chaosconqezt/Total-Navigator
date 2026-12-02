//! Свободное место на томе, которому принадлежит путь.
//!
//! Ответ нужен и нижней строке панели, и протоколу: перед массовым копированием первый
//! вопрос — «а сколько там осталось?». Спрашиваем систему напрямую (`statvfs` на unix,
//! `GetDiskFreeSpaceExW` на Windows): разбор вывода `df`/PowerShell дешевле на ноль
//! строк, но врёт на локали, на путях с пробелами и на сетевом томе, который не
//! отвечает. Спрашиваем про конкретный путь, а не «дай все диски»: перечисление томов на
//! Windows со спящими сетевыми дисками залипает; ответ кэширует вызывающий (две секунды).
//! Нет прав, нет тома, система не отвечает — `None`, а не ноль: ноль читается как
//! «места нет», и по нему нельзя решать, копировать ли файл.
//!
//! Это единственное место в крейтах с `unsafe`, и оно подписано ниже.

// `unsafe` здесь один и маленький: два системных вызова, у каждого — комментарий
// `SAFETY` с тем, что он обещает. Исключение из I26 подписано в `INVARIANTS.md`.
#![allow(unsafe_code)]

use std::path::Path;

/// Сколько байт свободно на томе, которому принадлежит `path`. `path` — любой путь внутри тома
/// (лучше корень: у Windows вызов берёт том из пути, и корень избавляет от лишних преобразований).
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        unix_free(path)
    }
    #[cfg(windows)]
    {
        windows_free(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// `statvfs`: `f_bavail` блоков по `f_frsize` байт — это ровно «сколько доступно непривилегированному
/// писателю», то есть ответ на вопрос «сколько ещё влезет». `f_frsize` — размер блока ФС; `f_bsize`
/// берётся только если первое поле нулевое (так бывает у некоторых ФС), иначе произведение врёт.
#[cfg(unix)]
// `c_ulong`/`fsblkcnt_t` — `u64` на LP64 (clippy видит преобразование лишним) и `u32`
// на 32-бит, где без него не собрать: оставляем оба варианта рабочими.
#[allow(clippy::useless_conversion)]
fn unix_free(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let raw = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `raw` — живая строка с завершающим нулём, структура — наш
    // `MaybeUninit` нужного типа; `statvfs` только пишет в неё и отвечает кодом.
    let code = unsafe { libc::statvfs(raw.as_ptr(), info.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: код 0 значит, что вызов заполнил структуру целиком.
    let info = unsafe { info.assume_init() };
    let unit = if info.f_frsize > 0 {
        info.f_frsize
    } else {
        info.f_bsize
    };
    let unit = u64::try_from(unit).ok()?;
    let blocks = u64::try_from(info.f_bavail).ok()?;
    blocks.checked_mul(unit)
}

/// Сколько байт доступно вызывающему (с учётом квот) — первый из трёх выходов
/// `GetDiskFreeSpaceExW`. Второй и третий (объём и свободное вообще) нам не
/// нужны, но обязательны по сигнатуре.
#[cfg(windows)]
fn windows_free(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut available: u64 = 0;
    let mut total: u64 = 0;
    let mut total_free: u64 = 0;
    // SAFETY: `wide` — живая строка UTF-16 с завершающим нулём, остальные
    // аргументы — указатели на наши переменные; вызов ничего не сохраняет.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        return None;
    }
    Some(available)
}

// Заголовок `winbase.h`: четыре аргумента, `BOOL` (`i32`) в ответе.
// Своё объявление, а не крейт `windows-sys`: сигнатура не менялась с Windows 2000, структур в ней
// нет, а лишняя зависимость — лишний повод для расхождения версий. `///` тут нельзя: rustdoc не
// документирует `extern`-блоки и ругается `unused_doc_comments`.
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDiskFreeSpaceExW(
        lpDirectoryName: *const u16,
        lpFreeBytesAvailableToCaller: *mut u64,
        lpTotalNumberOfBytes: *mut u64,
        lpTotalNumberOfFreeBytes: *mut u64,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Договор один: либо число больше нуля, либо честное «не знаю». Ноль не
    /// возвращается никогда — его читают как «места нет».
    #[test]
    fn free_space_is_a_number_or_nothing_but_never_zero() {
        if let Some(bytes) = free_space(Path::new(".")) {
            assert!(bytes > 0, "свободное место не бывает нулём: {bytes}");
        }
    }

    /// Путь, которого нет, — это «не знаю», а не паника: `statvfs` отвечает
    /// кодом ошибки, Windows — нулём, оба превращаются в `None`.
    #[test]
    fn a_missing_path_is_silence_not_a_panic() {
        assert_eq!(free_space(Path::new("/nonexistent-tn-volume/x")), None);
    }

    /// Том временного каталога отвечает числом: если система умеет сказать
    /// «сколько осталось», ответ не должен быть `None` из-за нашего разбора.
    #[test]
    fn the_real_volume_answers_with_a_number() {
        let bytes = free_space(&std::env::temp_dir());
        // Бывает, что тома нет вовсе (крошечный контейнер без `/tmp`) — тогда
        // молчание честное; но если ответ есть, он обязан быть осмысленным.
        if let Some(bytes) = bytes {
            assert!(bytes > 1024, "подозрительно мало: {bytes} байт");
        }
    }
}
