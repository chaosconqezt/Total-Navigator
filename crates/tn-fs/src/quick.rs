//! Быстрый просмотр (`Ctrl+Q`): содержимое строки под курсором без `F3`.
//! Отдельно от просмотрщика: `F3` — окно, его открывают и закрывают, а быстрый просмотр живёт рядом
//! с панелью и меняется вместе с курсором. Поэтому здесь только первые строки и карточка: без
//! прокрутки, поиска и кодировок на запись. Читает файл рабочий поток (`tn_shell::jobs`).

use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::FsError;

/// Сколько строк показывает быстрый просмотр. Меньше окна панели — иначе
/// это уже не «взгляд», а чтение.
pub const QUICK_LINES: usize = 16;

/// Сколько байт текста читаем: 64 КБ хватает на `QUICK_LINES` строк любого
/// разумного файла и не тянет мегабайты ради шестнадцати строк.
pub const QUICK_BYTES: u64 = 64 * 1024;

/// Что показать о строке под курсором.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickView {
    pub path: PathBuf,
    /// `dir`, `image`, `text`, `hex` — вид содержимого.
    pub kind: &'static str,
    /// Строка под заголовком: `PNG 640×480 · 12 Кб`, `UTF-8 · 320 строк`, …
    pub note: String,
    /// Строки для показа. У картинки и каталога — свои, без содержимого файла.
    pub lines: Vec<String>,
}

impl QuickView {
    /// Заголовок панели быстрого просмотра: имя файла.
    pub fn title(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// Собрать быстрый просмотр для пути: каталог — список первых имён; картинка — карточка формата и
/// размеров; текст — первые строки; всё остальное — hex-дамп, как в `F3` для двоичных файлов.
pub fn quick_view(path: impl AsRef<Path>) -> Result<QuickView, FsError> {
    let path = path.as_ref();
    let metadata = std::fs::metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if metadata.is_dir() {
        return directory_view(path);
    }
    if let Some(info) = crate::image::image_info(path) {
        return Ok(QuickView {
            path: path.to_path_buf(),
            kind: "image",
            note: format!("{} · {}", info.label(), size_text(metadata.len())),
            // Подсказка вместо пикселей: `Ctrl+Shift+F1` — режим эскизов.
            lines: vec!["картинка: миниатюра — режим эскизов (Ctrl+Shift+F1)".to_string()],
        });
    }
    match crate::textfile::read_text_file(path, QUICK_BYTES) {
        Ok(file) => Ok(text_view(path, file)),
        // Двоичный файл текстом не читается — показываем hex, а не отказ.
        Err(FsError::NotText { .. }) => hex_view(path, metadata.len()),
        Err(error) => Err(error),
    }
}

fn directory_view(path: &Path) -> Result<QuickView, FsError> {
    // Удерживаются только первые `QUICK_LINES` имён в сортировке (список всегда
    // отсортирован): имя вне окна в него не вставляется, а `total` считается точно.
    // Каталог на миллион записей не превращается в миллион строк ради шестнадцати.
    let mut names: Vec<String> = Vec::new();
    let mut total = 0usize;
    let entries = std::fs::read_dir(path).map_err(|error| FsError::from_io(&error, path))?;
    for entry in entries {
        let entry = entry.map_err(|error| FsError::from_io(&error, path))?;
        total += 1;
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = entry
            .file_type()
            .map_err(|error| FsError::from_io(&error, &entry.path()))?
            .is_dir();
        let shown = if is_dir { format!("{name}/") } else { name };
        let at = names
            .binary_search(&shown)
            .unwrap_or_else(|at| at);
        if at < QUICK_LINES {
            names.insert(at, shown);
            names.truncate(QUICK_LINES);
        }
    }
    Ok(QuickView {
        path: path.to_path_buf(),
        kind: "dir",
        note: format!("каталог · записей: {total}"),
        lines: names,
    })
}

fn text_view(path: &Path, file: crate::textfile::TextFile) -> QuickView {
    let lines: Vec<String> = file
        .text
        .lines()
        .take(QUICK_LINES)
        .map(str::to_string)
        .collect();
    let total = file.text.lines().count();
    // Прочитан только префикс (`truncated`): его число строк — нижняя граница,
    // а не общее число строк файла. Называть его общим — врать подписью.
    let (count_text, more) = if file.truncated {
        (
            format!("не меньше {total}"),
            format!(" · показаны первые {}", lines.len()),
        )
    } else if total > lines.len() {
        (
            total.to_string(),
            format!(" · показаны первые {}", lines.len()),
        )
    } else {
        (total.to_string(), String::new())
    };
    QuickView {
        path: path.to_path_buf(),
        kind: "text",
        note: format!("{} · строк {count_text}{more}", file.encoding.label()),
        lines,
    }
}

fn hex_view(path: &Path, size: u64) -> Result<QuickView, FsError> {
    // Читаем только то, что поместится на экран: `std::fs::read` тянул в память
    // весь файл ради 256 байт, и `Ctrl+Q` на образе диска стоил гигабайты.
    const SHOWN: usize = QUICK_LINES * 16;
    let mut bytes = Vec::new();
    // Отказ чтения не выдаём за пустой hex; Linux открывает проверенный объект.
    let file = crate::ops::open_regular_for_copy(path)?;
    file.take(SHOWN as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| FsError::from_io(&error, path))?;
    let lines: Vec<String> = bytes
        .chunks(16)
        .enumerate()
        .map(|(index, chunk)| {
            let hex: Vec<String> = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
            let text: String = chunk
                .iter()
                .map(|byte| {
                    if byte.is_ascii_graphic() || *byte == b' ' {
                        char::from(*byte)
                    } else {
                        '.'
                    }
                })
                .collect();
            format!("{:08x}  {:<47}  |{}|", index * 16, hex.join(" "), text)
        })
        .collect();
    Ok(QuickView {
        path: path.to_path_buf(),
        kind: "hex",
        // Размер — файла, а не прочитанного куска: кусок теперь маленький.
        note: format!("двоичный · {size} байт"),
        lines,
    })
}

/// Размер для подписи: `512 Б`, `12 Кб`, `3.4 Мб` — коротко, как в панели. Правило одно на всё
/// приложение (`tn_core::units::size_text`): своя копия не знала `Гб` и звала 2 ГБ `2048.0 Мб`.
fn size_text(bytes: u64) -> String {
    tn_core::units::size_text(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work_dir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tn-quick-{}-{name}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог теста");
        dir
    }

    #[test]
    fn text_file_shows_first_lines_and_its_encoding() {
        let dir = work_dir("text");
        let path = dir.join("note.txt");
        let mut text = String::new();
        for index in 1..=40 {
            text.push_str(&format!("строка {index}\n"));
        }
        std::fs::write(&path, text).expect("файл");
        let view = quick_view(&path).expect("просмотр");
        assert_eq!(view.kind, "text");
        assert_eq!(view.lines.len(), QUICK_LINES, "ровно окно просмотра");
        assert_eq!(view.lines[0], "строка 1");
        assert!(view.note.contains("строк 40"), "{}", view.note);
        assert!(view.note.contains("показаны первые"), "{}", view.note);
        assert_eq!(view.title(), "note.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncated_text_does_not_claim_the_prefix_count_is_the_file_total() {
        let dir = work_dir("truncated");
        let path = dir.join("big.txt");
        let line = "x".repeat(100);
        let mut text = String::new();
        for _ in 0..2000 {
            text.push_str(&line);
            text.push('\n');
        }
        std::fs::write(&path, text).expect("файл");
        let view = quick_view(&path).expect("просмотр");
        assert_eq!(view.kind, "text");
        assert!(
            view.note.contains("не меньше"),
            "префикс не выдаётся за итог: {}",
            view.note
        );
        assert!(view.note.contains("показаны первые"), "{}", view.note);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn binary_file_is_shown_as_hex_instead_of_refused() {
        let dir = work_dir("binary");
        let path = dir.join("data.bin");
        std::fs::write(&path, [0u8, 1, 2, 3, b'A', b'B', 255, 0, 9]).expect("файл");
        let view = quick_view(&path).expect("просмотр");
        assert_eq!(view.kind, "hex");
        assert!(
            view.lines[0].starts_with("00000000  00 01 02 03"),
            "{}",
            view.lines[0]
        );
        assert!(view.lines[0].contains("|....AB...|"), "{}", view.lines[0]);
        assert!(view.note.contains("9 байт"), "{}", view.note);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_huge_binary_is_read_only_as_far_as_the_screen() {
        // 1 МБ нулей: раньше `Ctrl+Q` читал файл целиком ради 16 строк, теперь —
        // только 256 байт, а размер в подписи берётся из метаданных.
        let dir = work_dir("huge-binary");
        let path = dir.join("disk.img");
        std::fs::write(&path, vec![0u8; 1 << 20]).expect("файл");
        let view = quick_view(&path).expect("просмотр");
        assert_eq!(view.kind, "hex");
        assert_eq!(view.lines.len(), QUICK_LINES, "ровно окно просмотра");
        assert!(view.note.contains("1048576 байт"), "{}", view.note);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directory_lists_names_and_says_how_many() {
        let dir = work_dir("dir");
        std::fs::create_dir_all(dir.join("sub")).expect("каталог");
        std::fs::write(dir.join("a.txt"), "a").expect("файл");
        let view = quick_view(&dir).expect("просмотр");
        assert_eq!(view.kind, "dir");
        assert_eq!(view.lines, vec!["a.txt".to_string(), "sub/".to_string()]);
        assert!(view.note.contains("записей: 2"), "{}", view.note);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_is_a_card_with_format_and_size() {
        let dir = work_dir("image");
        let path = dir.join("wide.png");
        // Минимальный PNG: сигнатуры достаточно, декодер здесь не нужен.
        let mut header = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR".to_vec();
        header.extend_from_slice(&200u32.to_be_bytes());
        header.extend_from_slice(&100u32.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        std::fs::write(&path, &header).expect("файл");
        let view = quick_view(&path).expect("просмотр");
        assert_eq!(view.kind, "image");
        assert!(view.note.starts_with("PNG 200×100"), "{}", view.note);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_is_an_error_with_a_code() {
        let dir = work_dir("missing");
        match quick_view(dir.join("нет.txt")) {
            Err(error) => assert_eq!(error.code(), "not-found"),
            Ok(view) => panic!("файла нет, а просмотр есть: {view:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
