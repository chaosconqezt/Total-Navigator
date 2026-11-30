//! Чтение файла для просмотра: строки плюс честные признаки того, что показано
//! не всё.
//!
//! Просмотр (`F3`) открывает файл целиком в память **с пределом**: гигабайтный
//! лог не должен съесть память окна. Поэтому у результата есть `truncated`,
//! `binary` и `bytes` — вьюха обязана сказать «показано начало», а не молча
//! оборвать файл.
//!
//! Что здесь решается один раз и для окна, и для протокола:
//! - `\r\n` — разделитель строк, а не часть текста: в строках остаётся только `\r`-чистый текст;
//! - BOM в начале UTF-8 не показывается (он не часть первой строки);
//! - негодный UTF-8 не ошибка: файл читается с заменой, признак остаётся в `lossy`;
//! - NUL в первых килобайтах — признак двоичного файла: строк у него нет.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::FsError;

/// Сколько байт показываем. Дальше — «файл больше, показано начало».
pub const VIEW_LIMIT: u64 = 1 << 20;

/// Сколько байт смотрим, чтобы решить, двоичный ли файл.
const SNIFF: usize = 8 * 1024;

/// Файл, готовый к показу.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFile {
    pub path: PathBuf,
    /// Размер файла на диске: он больше `lines` при обрезке.
    pub bytes: u64,
    pub lines: Vec<String>,
    /// Файл длиннее `VIEW_LIMIT`: показано начало.
    pub truncated: bool,
    /// В первых килобайтах есть NUL: показывать нечего.
    pub binary: bool,
    /// В файле были `\r\n` — важно для правки, чтобы не переписать переводы.
    pub crlf: bool,
    /// Был BOM UTF-8: он снят с первой строки.
    pub bom: bool,
    /// Негодный UTF-8 заменён символом-заменителем.
    pub lossy: bool,
}

impl TextFile {
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Строка по номеру с единицы — для протокола и поиска.
    pub fn line(&self, number: usize) -> Option<&str> {
        number
            .checked_sub(1)
            .and_then(|index| self.lines.get(index))
            .map(String::as_str)
    }
}

/// Прочитать файл для просмотра. Каталог — не файл: `is-a-directory`.
pub fn read_text(path: &Path) -> Result<TextFile, FsError> {
    let metadata = std::fs::metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if metadata.is_dir() {
        return Err(FsError::IsADirectory {
            path: path.to_path_buf(),
        });
    }

    let file = std::fs::File::open(path).map_err(|error| FsError::from_io(&error, path))?;
    let mut data = Vec::new();
    file.take(VIEW_LIMIT)
        .read_to_end(&mut data)
        .map_err(|error| FsError::from_io(&error, path))?;

    let truncated = metadata.len() > VIEW_LIMIT;
    let binary = data.iter().take(SNIFF).any(|byte| *byte == 0);

    let mut bom = false;
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        data.drain(..3);
        bom = true;
    }

    let crlf = data.windows(2).any(|window| window == b"\r\n");
    let (text, lossy) = match String::from_utf8(data) {
        Ok(text) => (text, false),
        // Обрезка по пределу может разрезать символ — это не ошибка файла.
        Err(error) => (
            String::from_utf8_lossy(error.as_bytes()).into_owned(),
            true,
        ),
    };

    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
        .collect();
    // «a\n» — одна строка, а не строка и пустая после неё.
    if text.ends_with('\n') {
        lines.pop();
    }
    if text.is_empty() {
        lines.clear();
    }

    Ok(TextFile {
        path: path.to_path_buf(),
        bytes: metadata.len(),
        lines: if binary { Vec::new() } else { lines },
        truncated,
        binary,
        crlf,
        bom,
        lossy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tn-text-{}-{name}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("каталог теста");
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("файл теста");
        path
    }

    #[test]
    fn line_endings_are_not_part_of_the_text() {
        let path = temp_file("crlf.txt", b"alpha\r\nbeta\r\ngamma");
        let file = read_text(&path).expect("прочитано");
        assert_eq!(file.lines, vec!["alpha", "beta", "gamma"]);
        assert!(file.crlf, "переводы строк запомнены для правки");
        assert!(!file.truncated && !file.binary);
    }

    #[test]
    fn a_trailing_newline_does_not_add_a_phantom_line() {
        let path = temp_file("tail.txt", b"one\ntwo\n");
        let file = read_text(&path).expect("прочитано");
        assert_eq!(file.lines, vec!["one", "two"]);
        assert_eq!(file.line(2), Some("two"));
        assert_eq!(file.line(3), None);
    }

    #[test]
    fn a_bom_is_not_shown_as_part_of_the_first_line() {
        let path = temp_file("bom.txt", b"\xEF\xBB\xBFhello\nworld");
        let file = read_text(&path).expect("прочитано");
        assert_eq!(file.lines, vec!["hello", "world"]);
        assert!(file.bom);
    }

    #[test]
    fn bad_utf8_is_replaced_and_flagged_not_an_error() {
        let path = temp_file("bad.txt", &[b'a', 0xFF, b'b', b'\n']);
        let file = read_text(&path).expect("файл испорчен, но читается");
        assert!(file.lossy, "признак замены выставлен");
        assert!(file.lines[0].starts_with('a') && file.lines[0].ends_with('b'));
    }

    #[test]
    fn a_nul_byte_means_binary_and_no_lines() {
        let path = temp_file("bin.dat", &[0x7F, b'E', b'L', b'F', 0, 0, 1]);
        let file = read_text(&path).expect("прочитано");
        assert!(file.binary);
        assert!(file.lines.is_empty(), "{:?}", file.lines);
    }

    #[test]
    fn a_directory_is_not_a_file() {
        let path = temp_file("plain.txt", b"x");
        let dir = path.parent().expect("каталог").to_path_buf();
        let error = read_text(&dir).expect_err("каталог не файл");
        assert_eq!(error.code(), "is-a-directory");
    }

    #[test]
    fn a_missing_file_is_not_found() {
        let path = temp_file("gone.txt", b"x");
        std::fs::remove_file(&path).expect("удалён");
        let error = read_text(&path).expect_err("файла нет");
        assert_eq!(error.code(), "not-found");
    }

    #[test]
    fn a_big_file_is_cut_at_the_limit_and_says_so() {
        let path = temp_file("big.txt", b"");
        let line = b"0123456789abcdef\n";
        let mut data = Vec::new();
        while (data.len() as u64) < VIEW_LIMIT + line.len() as u64 {
            data.extend_from_slice(line);
        }
        std::fs::write(&path, &data).expect("большой файл");
        let file = read_text(&path).expect("прочитано");
        assert!(file.truncated, "обрезка видна снаружи");
        assert_eq!(file.bytes, data.len() as u64, "размер настоящий");
        assert!(file.lines.len() as u64 <= VIEW_LIMIT / line.len() as u64 + 1);
    }
}
