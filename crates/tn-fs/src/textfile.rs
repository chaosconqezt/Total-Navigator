//! Чтение и запись текста с определением кодировки и концов строк.
//! Редактор не должен молча портить файл: кодировка определяется по BOM, валидному UTF-8 или
//! статистике `chardetng`, запись идёт обратно в той же кодировке. Внутри буфера переводы строк
//! всегда `\n`, целевой EOL восстанавливается при сохранении.

use std::io::Read;
use std::path::Path;
use std::time::SystemTime;

use encoding_rs::Encoding;

use crate::error::FsError;

/// Поддерживаемые кодировки: BOM-варианты UTF и распространённые однобайтовые
/// наборы. Список же служит ручным переопределением в редакторе.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1251,
    Windows1252,
    Ibm866,
    Koi8R,
    Iso8859_5,
    ShiftJis,
    Gbk,
    Big5,
    EucKr,
}

impl TextEncoding {
    /// Все варианты в порядке показа в выпадающем списке.
    pub const ALL: [Self; 13] = [
        Self::Utf8,
        Self::Utf8Bom,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Windows1251,
        Self::Windows1252,
        Self::Ibm866,
        Self::Koi8R,
        Self::Iso8859_5,
        Self::ShiftJis,
        Self::Gbk,
        Self::Big5,
        Self::EucKr,
    ];

    /// Стабильное техническое имя кодировки.
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Windows1251 => "Windows-1251",
            Self::Windows1252 => "Windows-1252",
            Self::Ibm866 => "IBM866",
            Self::Koi8R => "KOI8-R",
            Self::Iso8859_5 => "ISO-8859-5",
            Self::ShiftJis => "Shift_JIS",
            Self::Gbk => "GBK",
            Self::Big5 => "Big5",
            Self::EucKr => "EUC-KR",
        }
    }

    /// Кодировка по имени из выпадающего списка.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|encoding| encoding.label() == label)
    }

    /// UTF-16 хранит перевод строки двумя байтами.
    pub(crate) fn is_utf16(self) -> bool {
        matches!(self, Self::Utf16Le | Self::Utf16Be)
    }

    fn codec(self) -> Option<&'static Encoding> {
        match self {
            Self::Utf8 | Self::Utf8Bom | Self::Utf16Le | Self::Utf16Be => None,
            Self::Windows1251 => Some(encoding_rs::WINDOWS_1251),
            Self::Windows1252 => Some(encoding_rs::WINDOWS_1252),
            Self::Ibm866 => Some(encoding_rs::IBM866),
            Self::Koi8R => Some(encoding_rs::KOI8_R),
            Self::Iso8859_5 => Some(encoding_rs::ISO_8859_5),
            Self::ShiftJis => Some(encoding_rs::SHIFT_JIS),
            Self::Gbk => Some(encoding_rs::GBK),
            Self::Big5 => Some(encoding_rs::BIG5),
            Self::EucKr => Some(encoding_rs::EUC_KR),
        }
    }
}

/// Концы строк файла.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub const ALL: [Self; 2] = [Self::Lf, Self::Crlf];

    /// Подпись для выпадающего списка.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }

    /// EOL по подписи.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|ending| ending.label() == label)
    }

    /// Преобладающий EOL в уже декодированном тексте.
    pub fn detect(text: &str) -> Self {
        let crlf = text.matches("\r\n").count();
        let lf = text.matches('\n').count();
        if crlf > 0 && crlf >= lf.saturating_sub(crlf) {
            Self::Crlf
        } else {
            Self::Lf
        }
    }

    /// Приводит `\n` буфера к выбранному EOL.
    pub fn apply(self, text: &str) -> String {
        let normalized = normalize_newlines(text);
        match self {
            Self::Lf => normalized,
            Self::Crlf => normalized.replace('\n', "\r\n"),
        }
    }
}

/// Снимок метаданных файла для обнаружения внешних изменений.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    pub modified: Option<SystemTime>,
}

/// Файл, прочитанный для редактора.
#[derive(Debug)]
pub struct TextFile {
    /// Текст с `\n` в качестве перевода строки.
    pub text: String,
    /// Определённая или выбранная кодировка.
    pub encoding: TextEncoding,
    /// EOL, который будет восстановлен при сохранении.
    pub line_ending: LineEnding,
    /// Исходные байты целиком: повторное декодирование при смене кодировки.
    pub bytes: Vec<u8>,
    pub stamp: FileStamp,
    pub size: u64,
    pub truncated: bool,
}

/// Результат успешной записи.
#[derive(Debug)]
pub struct WrittenText {
    pub stamp: FileStamp,
    pub bytes: Vec<u8>,
}

/// Читает текстовый файл и определяет его кодировку.
pub fn read_text_file(path: impl AsRef<Path>, limit: u64) -> Result<TextFile, FsError> {
    let path = path.as_ref().to_path_buf();
    let metadata = std::fs::metadata(&path).map_err(|error| FsError::from_io(&error, &path))?;
    if metadata.is_dir() {
        return Err(FsError::IsADirectory { path });
    }

    let file = std::fs::File::open(&path).map_err(|error| FsError::from_io(&error, &path))?;
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| FsError::from_io(&error, &path))?;

    let truncated = metadata.len() > limit;
    let encoding = detect_encoding(&bytes);
    if is_binary(&bytes, encoding) {
        return Err(FsError::NotText { path });
    }

    if encoding.is_utf16() && !truncated {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| {
            if encoding == TextEncoding::Utf16Le { u16::from_le_bytes([b[0], b[1]]) }
            else { u16::from_be_bytes([b[0], b[1]]) }
        }).collect();
        if bytes.len() % 2 != 0 || String::from_utf16(&units).is_err() {
            return Err(FsError::Io { path: Some(path), message: "invalid UTF-16; refusing lossy editing".to_string() });
        }
    }
    let decoded = decode_bytes(&bytes, encoding);
    Ok(TextFile {
        text: normalize_newlines(&decoded),
        encoding,
        line_ending: LineEnding::detect(&decoded),
        bytes,
        stamp: stamp_of(&metadata),
        size: metadata.len(),
        truncated,
    })
}

/// Записывает текст в существующий файл атомарно (`.tn-part-*` → `rename`),
/// сохраняя кодировку и концы строк файла.
pub fn write_text_file(
    path: impl AsRef<Path>,
    text: &str,
    encoding: TextEncoding,
    line_ending: LineEnding,
) -> Result<WrittenText, FsError> {
    write_text_file_checked(path, text, encoding, line_ending, None)
}

/// То же, но с обязательством: файл на диске должен быть тем самым, что читали.
/// `expected` — свёртка содержимого на момент чтения; сверка идёт **не до** копирования буфера, а перед
/// самой публикацией `.tn-part-*`: между проверкой и записью файл успевают поправить ещё раз, и подмена
/// снаружи уезжала бы под нашу правку молча (I14б). `None` — писать как есть (человек нажал «Перезаписать»).
pub fn write_text_file_checked(
    path: impl AsRef<Path>,
    text: &str,
    encoding: TextEncoding,
    line_ending: LineEnding,
    expected: Option<u64>,
) -> Result<WrittenText, FsError> {
    let path = path.as_ref().to_path_buf();
    let bytes = encode_text(text, encoding, line_ending).ok_or_else(|| FsError::Io {
        path: Some(path.clone()),
        message: format!("cannot encode text as {}", encoding.label()),
    })?;

    write_bytes_atomically_checked(&path, &bytes, expected)?;

    let metadata = std::fs::metadata(&path).map_err(|error| FsError::from_io(&error, &path))?;
    Ok(WrittenText {
        stamp: stamp_of(&metadata),
        bytes,
    })
}

/// Отпечаток содержимого: FNV-1a 64 по байтам. Метки файла мало: правка с тем же размером и той
/// же секундой не меняет `FileStamp`, а содержимое уже другое — свёртка ловит именно это.
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Отпечаток содержимого файла на диске, потоком (файл целиком в память не берём).
pub fn file_content_hash(path: impl AsRef<Path>) -> Result<u64, FsError> {
    use std::io::Read as _;
    let path = path.as_ref().to_path_buf();
    let mut file = std::fs::File::open(&path).map_err(|error| FsError::from_io(&error, &path))?;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| FsError::from_io(&error, &path))?;
        if read == 0 {
            break;
        }
        for byte in &buffer[..read] {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Ok(hash)
}

/// Метаданные файла для проверки перед перезаписью.
pub fn file_stamp(path: impl AsRef<Path>) -> Result<FileStamp, FsError> {
    let path = path.as_ref().to_path_buf();
    let metadata = std::fs::metadata(&path).map_err(|error| FsError::from_io(&error, &path))?;
    if metadata.is_dir() {
        return Err(FsError::IsADirectory { path });
    }
    Ok(stamp_of(&metadata))
}

/// Декодирует байты выбранной кодировкой и нормализует EOL.
pub fn decode_file_bytes(bytes: &[u8], encoding: TextEncoding) -> String {
    normalize_newlines(&decode_bytes(bytes, encoding))
}

/// Определяет кодировку по BOM, валидному UTF-8 или статистике.
pub fn detect_encoding(bytes: &[u8]) -> TextEncoding {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return TextEncoding::Utf8Bom;
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return TextEncoding::Utf16Le;
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return TextEncoding::Utf16Be;
    }
    if std::str::from_utf8(bytes).is_ok() {
        return TextEncoding::Utf8;
    }

    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let guessed = detector.guess(None, true);
    match guessed.name() {
        "UTF-8" => TextEncoding::Utf8,
        "windows-1251" => TextEncoding::Windows1251,
        "windows-1252" => TextEncoding::Windows1252,
        "IBM866" => TextEncoding::Ibm866,
        "KOI8-R" => TextEncoding::Koi8R,
        "ISO-8859-5" => TextEncoding::Iso8859_5,
        "Shift_JIS" => TextEncoding::ShiftJis,
        "GBK" => TextEncoding::Gbk,
        "Big5" => TextEncoding::Big5,
        "EUC-KR" => TextEncoding::EucKr,
        _ => TextEncoding::Windows1252,
    }
}

fn is_binary(bytes: &[u8], encoding: TextEncoding) -> bool {
    if matches!(encoding, TextEncoding::Utf16Le | TextEncoding::Utf16Be) {
        return false;
    }
    bytes.iter().take(64 * 1024).any(|byte| *byte == 0)
}

fn decode_bytes(bytes: &[u8], encoding: TextEncoding) -> String {
    match encoding {
        TextEncoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        TextEncoding::Utf8Bom => {
            String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes))
                .into_owned()
        }
        TextEncoding::Utf16Le => decode_utf16(bytes, true),
        TextEncoding::Utf16Be => decode_utf16(bytes, false),
        other => other
            .codec()
            .map(|codec| codec.decode_without_bom_handling(bytes).0.into_owned())
            .unwrap_or_default(),
    }
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let (chunks, _) = bytes.as_chunks::<2>();
    let mut units: Vec<u16> = chunks
        .iter()
        .map(|chunk| {
            if little_endian {
                u16::from_le_bytes([chunk[0], chunk[1]])
            } else {
                u16::from_be_bytes([chunk[0], chunk[1]])
            }
        })
        .collect();
    if units.first() == Some(&0xFEFF) {
        units.remove(0);
    }
    String::from_utf16_lossy(&units)
}

fn encode_text(text: &str, encoding: TextEncoding, line_ending: LineEnding) -> Option<Vec<u8>> {
    let text = line_ending.apply(text);
    match encoding {
        TextEncoding::Utf8 => Some(text.into_bytes()),
        TextEncoding::Utf8Bom => {
            let mut bytes = Vec::with_capacity(3 + text.len());
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            bytes.extend_from_slice(text.as_bytes());
            Some(bytes)
        }
        TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
            let little_endian = encoding == TextEncoding::Utf16Le;
            let mut bytes = Vec::with_capacity(2 + text.len() * 2);
            bytes.extend_from_slice(if little_endian {
                &[0xFF, 0xFE]
            } else {
                &[0xFE, 0xFF]
            });
            for unit in text.encode_utf16() {
                let encoded = if little_endian {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                };
                bytes.extend_from_slice(&encoded);
            }
            Some(bytes)
        }
        other => {
            let codec = other.codec()?;
            let (encoded, _, had_errors) = codec.encode(&text);
            (!had_errors).then(|| encoded.into_owned())
        }
    }
}

/// Атомарная запись: `.tn-part-*` в том же каталоге, затем `rename` (так же публикуются копии в `ops`):
/// пока файл не переименован, читатель видит либо старое содержимое целиком, либо новое. `expected` —
/// сверка содержимого цели, стоит **перед** `rename`: раньше проверять бессмысленно, между проверкой и
/// публикацией проходит всё время записи буфера.
fn write_bytes_atomically_checked(
    path: &Path,
    contents: &[u8],
    expected: Option<u64>,
) -> Result<(), FsError> {
    let Some(parent) = path.parent() else {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "у файла нет каталога".to_string(),
        });
    };
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Resolve an existing symlink: saving edits its target, not the link itself.
    let resolved = std::fs::canonicalize(path).map_err(|e| FsError::from_io(&e, path))?;
    let path = resolved.as_path();
    let parent = path.parent().unwrap_or(parent);
    let metadata = std::fs::metadata(path).map_err(|e| FsError::from_io(&e, path))?;
    let (temporary, mut file) = loop {
        let temporary = parent.join(format!(".tn-part-{}-edit-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        match options.open(&temporary) {
            Ok(file) => break (temporary, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(FsError::from_io(&e, path)),
        }
    };
    let result = (|| -> Result<(), FsError> {
        file.write_all(contents)
            .map_err(|error| FsError::from_io(&error, path))?;
        file.set_permissions(metadata.permissions())
            .map_err(|error| FsError::from_io(&error, path))?;
        file.sync_all()
            .map_err(|error| FsError::from_io(&error, path))?;
        drop(file);
        if let Some(expected) = expected {
            // Свёртку считаем по диску, а не по прочитанным ранее байтам:
            // вопрос ровно в том, что лежит там сейчас.
            if file_content_hash(path)? != expected {
                return Err(FsError::ChangedOnDisk {
                    path: path.to_path_buf(),
                });
            }
        }
        std::fs::rename(&temporary, path).map_err(|error| FsError::from_io(&error, path))
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn stamp_of(metadata: &std::fs::Metadata) -> FileStamp {
    FileStamp {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tn-textfile-{}-{name}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("каталог теста");
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("файл теста");
        path
    }

    #[test]
    fn cyrillic_windows_1251_is_recognized_and_written_back_the_same() {
        // Первая версия умела это и не портила файл: кодировку определяем,
        // а записываем той же самой, а не «в UTF-8, как получится».
        let original = encoding_rs::WINDOWS_1251.encode("привет, мир");
        let path = temp_file("cp1251.txt", &original.0);
        let file = read_text_file(&path, 1 << 20).expect("прочитано");
        assert_eq!(file.encoding, TextEncoding::Windows1251);
        assert_eq!(file.text, "привет, мир");

        write_text_file(&path, &file.text, file.encoding, file.line_ending).expect("записано");
        let bytes = std::fs::read(&path).expect("байты");
        assert_eq!(bytes, original.0);
    }

    #[test]
    fn crlf_survives_a_round_trip() {
        let path = temp_file("crlf.txt", b"one\r\ntwo\r\n");
        let file = read_text_file(&path, 1 << 20).expect("прочитано");
        assert_eq!(file.line_ending, LineEnding::Crlf);
        assert_eq!(file.text, "one\ntwo\n", "в буфере всегда \\n");
        write_text_file(&path, &file.text, file.encoding, file.line_ending).expect("записано");
        assert_eq!(std::fs::read(&path).expect("байты"), b"one\r\ntwo\r\n");
    }

    #[test]
    fn a_utf8_bom_is_kept_apart_from_the_text() {
        let path = temp_file("bom.txt", b"\xEF\xBB\xBFhello");
        let file = read_text_file(&path, 1 << 20).expect("прочитано");
        assert_eq!(file.encoding, TextEncoding::Utf8Bom);
        assert_eq!(file.text, "hello");
        write_text_file(&path, &file.text, file.encoding, file.line_ending).expect("записано");
        assert_eq!(std::fs::read(&path).expect("байты"), b"\xEF\xBB\xBFhello");
    }

    #[test]
    fn a_binary_file_is_named_as_such_instead_of_shown_as_text() {
        let path = temp_file("bin.dat", &[0x7F, b'E', b'L', b'F', 0, 0, 1]);
        let error = read_text_file(&path, 1 << 20).expect_err("двоичный");
        assert_eq!(error.code(), "not-text");
    }

    #[test]
    fn a_directory_is_not_a_file_to_read() {
        let path = temp_file("plain.txt", b"x");
        let dir = path.parent().expect("каталог").to_path_buf();
        let error = read_text_file(&dir, 1 << 20).expect_err("каталог");
        assert_eq!(error.code(), "is-a-directory");
    }

    #[test]
    fn a_big_file_is_cut_at_the_limit_and_says_so() {
        let path = temp_file("big.txt", b"");
        let line = b"0123456789abcdef\n";
        let mut data = Vec::new();
        while data.len() < 4096 + line.len() {
            data.extend_from_slice(line);
        }
        std::fs::write(&path, &data).expect("большой файл");
        let file = read_text_file(&path, 4096).expect("прочитано");
        assert!(file.truncated, "обрезка видна снаружи");
        assert_eq!(file.size, data.len() as u64, "размер настоящий");
    }

    #[test]
    fn writing_leaves_no_temporary_file_behind() {
        let path = temp_file("atomic.txt", b"old");
        write_text_file(&path, "new", TextEncoding::Utf8, LineEnding::Lf).expect("записано");
        assert_eq!(std::fs::read(&path).expect("байты"), b"new");
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().expect("каталог"))
            .expect("каталог читается")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-part-"))
            .collect();
        assert!(leftovers.is_empty(), "остались временные файлы: {leftovers:?}");
    }

    #[test]
    fn the_stamp_changes_when_the_file_changes() {
        let path = temp_file("stamp.txt", b"one");
        let before = file_stamp(&path).expect("отпечаток");
        std::fs::write(&path, b"one and more").expect("правка снаружи");
        let after = file_stamp(&path).expect("отпечаток");
        assert_ne!(before, after, "внешняя правка видна по отпечатку");
    }
}
