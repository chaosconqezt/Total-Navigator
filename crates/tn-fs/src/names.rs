//! Правила имён: имя проверяется по правилам места назначения (инвариант I18).
//!
//! Здесь — чистые функции без ввода-вывода, поэтому они же используются
//! диалогами создания и переименования до обращения к диску.

/// Чем плохо имя. Каждый случай — отдельный вариант: текст пишет вьюха.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    Empty,
    ForbiddenChar(char),
    /// Windows хранит имя без конечных точек и пробелов, то есть сохранит его иначе.
    TrailingDotOrSpace,
    /// `CON`, `PRN`, `AUX`, `NUL`, `COM1…9`, `LPT1…9`, `CONIN$`, `CONOUT$` — в любом регистре и с любым расширением.
    ReservedWindowsName,
    TooLong,
    /// `/` и NUL запрещены на любой платформе; на Windows ещё и `\`.
    PathSeparator,
    /// `.` и `..` — это не имена, а ссылки на каталоги: с ними «новое имя»
    /// означает выход из текущей папки (песочницы).
    DotOrDotDot,
}

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6",
    "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Стебель до первой точки — именно его Windows сверяет с именами устройств.
fn windows_stem(name: &str) -> &str {
    match name.find('.') {
        Some(dot) => &name[..dot],
        None => name,
    }
}

pub fn is_reserved_windows_name(name: &str) -> bool {
    let stem = windows_stem(name).trim_end_matches([' ', '.']).trim();
    WINDOWS_RESERVED
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(stem))
}

pub fn forbidden_windows_char(name: &str) -> Option<char> {
    name.chars()
        .find(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (*c as u32) < 0x20)
}

/// Проверка имени для Windows. `max_len` — в UTF-16 единицах (255 на компонент).
pub fn check_windows_name(name: &str) -> Result<(), NameProblem> {
    if name.is_empty() {
        return Err(NameProblem::Empty);
    }
    // `\` на Windows — разделитель пути: имя с ним означает запись в другой
    // каталог (`..\\..\\evil`, `\\\\сервер\\ресурс\\x`), то есть выход из папки.
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(NameProblem::PathSeparator);
    }
    if name == "." || name == ".." {
        return Err(NameProblem::DotOrDotDot);
    }
    if let Some(ch) = forbidden_windows_char(name) {
        return Err(NameProblem::ForbiddenChar(ch));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(NameProblem::TrailingDotOrSpace);
    }
    if is_reserved_windows_name(name) {
        return Err(NameProblem::ReservedWindowsName);
    }
    if name.encode_utf16().count() > 255 {
        return Err(NameProblem::TooLong);
    }
    Ok(())
}

/// Проверка имени для Unix: байты, `/` и NUL запрещены, длина по `f_namelen`
/// (по умолчанию 255 байт — консервативно, пока монтирование не сказало иначе).
pub fn check_unix_name(name: &str) -> Result<(), NameProblem> {
    if name.is_empty() {
        return Err(NameProblem::Empty);
    }
    if name.contains('/') || name.contains('\0') {
        return Err(NameProblem::PathSeparator);
    }
    if name == "." || name == ".." {
        return Err(NameProblem::DotOrDotDot);
    }
    if name.len() > 255 {
        return Err(NameProblem::TooLong);
    }
    Ok(())
}

/// Проверка по текущей платформе сборки.
pub fn check_name(name: &str) -> Result<(), NameProblem> {
    if cfg!(windows) {
        check_windows_name(name)
    } else {
        check_unix_name(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_device_names_are_reserved_in_any_case_with_any_extension() {
        for name in ["CON", "con.txt", "Aux.tar.gz", "NUL", "COM1.log", "lpt9", "CONOUT$", " con"] {
            assert_eq!(
                check_windows_name(name),
                Err(NameProblem::ReservedWindowsName),
                "{name}"
            );
        }
        assert_eq!(check_windows_name(" nul "), Err(NameProblem::TrailingDotOrSpace));
        assert_eq!(check_windows_name("console.txt"), Ok(()));
        assert_eq!(check_windows_name("COM10.txt"), Ok(()));
    }

    #[test]
    fn windows_rejects_trailing_dot_or_space_and_forbidden_chars() {
        assert_eq!(check_windows_name("name."), Err(NameProblem::TrailingDotOrSpace));
        assert_eq!(check_windows_name("name "), Err(NameProblem::TrailingDotOrSpace));
        assert_eq!(
            check_windows_name("a<b.txt"),
            Err(NameProblem::ForbiddenChar('<'))
        );
        assert_eq!(check_windows_name(".."), Err(NameProblem::DotOrDotDot));
        assert_eq!(check_windows_name("."), Err(NameProblem::DotOrDotDot));
    }

    #[test]
    fn a_name_can_never_point_outside_the_folder() {
        // Имя — это один компонент пути. Всё, что означает «другой каталог»,
        // обязано быть отвергнуто до диска: иначе `join` уводит запись из песочницы.
        for escape in [
            "..",
            ".",
            "../..",
            "..\\..\\evil",
            "sub\\file.txt",
            "C:\\Windows\\System32\\evil.txt",
            "C:evil.txt",
            "\\\\server\\share\\evil.txt",
            "\\\\?\\C:\\evil.txt",
            "\\\\.\\PhysicalDrive0",
            "file.txt:stream",
            "file.txt::$DATA",
            "name.",
            "name ",
            "CON",
            "nul.txt",
            "a/b",
            "",
        ] {
            assert!(
                check_windows_name(escape).is_err(),
                "Windows: имя {escape:?} открывает путь за пределы каталога"
            );
        }
        for name in ["ordinary.txt", "с пробелом.txt", "точка.в.имени.txt", "...txt"] {
            assert_eq!(check_windows_name(name), Ok(()), "{name}");
        }

        // На Unix `\\` — обычный символ имени, но `.` и `..` тоже не имена.
        assert_eq!(check_unix_name(".."), Err(NameProblem::DotOrDotDot));
        assert_eq!(check_unix_name("."), Err(NameProblem::DotOrDotDot));
        assert_eq!(check_unix_name("back\\slash.txt"), Ok(()));
    }

    #[test]
    fn length_is_counted_in_utf16_units() {
        let long = "я".repeat(200); // 200 символов = 200 UTF-16 единиц
        assert_eq!(check_windows_name(&long), Ok(()));
        let too_long = "я".repeat(256);
        assert_eq!(check_windows_name(&too_long), Err(NameProblem::TooLong));
    }

    #[test]
    fn unix_rejects_separator_and_counts_bytes() {
        assert_eq!(check_unix_name("a/b"), Err(NameProblem::PathSeparator));
        assert_eq!(check_unix_name("ok name.txt"), Ok(()));
        assert_eq!(check_unix_name(&"я".repeat(128)), Err(NameProblem::TooLong));
    }
}
