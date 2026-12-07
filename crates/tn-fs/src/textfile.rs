//! Чтение и запись текста с определением кодировки и концов строк.
//! Редактор не должен молча портить файл: кодировка определяется по BOM, валидному UTF-8 или
//! статистике `chardetng`, запись идёт обратно в той же кодировке. Внутри буфера переводы строк
//! всегда `\n`, целевой EOL восстанавливается при сохранении.

use std::io::Read;
use std::path::{Path, PathBuf};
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
    /// Одиночный `CR`: старые файлы Mac и текст, собранный не нами. Пока его не было в модели,
    /// чтение сводило такой файл к `LF`, и сохранение без единой правки меняло байты.
    Cr,
}

impl LineEnding {
    pub const ALL: [Self; 3] = [Self::Lf, Self::Crlf, Self::Cr];

    /// Подпись для выпадающего списка.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
            Self::Cr => "CR",
        }
    }

    /// Чем кончается строка в байтах: ровно эти байты и уйдут в файл.
    pub fn text(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
            Self::Cr => "\r",
        }
    }

    /// EOL по подписи.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|ending| ending.label() == label)
    }

    /// Преобладающий EOL в уже декодированном тексте: три стиля считаются по отдельности,
    /// иначе одиночный `CR` проигрывал бы по определению.
    pub fn detect(text: &str) -> Self {
        let counts = count_endings(text);
        let best = counts
            .into_iter()
            .max_by_key(|(_, count)| *count)
            .unwrap_or((Self::Lf, 0));
        if best.1 == 0 { Self::Lf } else { best.0 }
    }

    /// Приводит `\n` буфера к выбранному EOL.
    pub fn apply(self, text: &str) -> String {
        let normalized = normalize_newlines(text);
        match self {
            Self::Lf => normalized,
            Self::Crlf => normalized.replace('\n', "\r\n"),
            Self::Cr => normalized.replace('\n', "\r"),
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
    /// В файле концы строк разные: есть и `\r\n`, и одиночный `\n`. Текст отдаётся с `\n`
    /// (как всегда), поэтому без этого признака запись молча сводит файл к одному стилю.
    pub mixed: bool,
    /// Концы строк файла по номерам строк — то, чем «оставить как было» возвращает файл
    /// к прежнему виду, а не сваливает всё к одному стилю.
    pub eols: Vec<LineEnding>,
}

/// Результат успешной записи.
#[derive(Debug)]
pub struct WrittenText {
    pub stamp: FileStamp,
    pub bytes: Vec<u8>,
    /// Концы строк, которые легли в файл, по номерам строк: окно берёт их себе, чтобы
    /// следующий `F2` не спрашивал о том, о чём уже ответили.
    pub eols: Vec<LineEnding>,
    /// В записанном файле концы строк разные.
    pub mixed: bool,
    /// Предупреждения об успешной публикации, в том числе сохранённые временные имена.
    pub warnings: Vec<String>,
}

/// Предел текста для всех, кто читает файл целиком: показ `F3`, буфер правки `F4` и
/// всё, что спрашивает «файл прочитан весь?». Одно число на дерево: предел в два
/// значения разъезжается молча (в дереве уже лежал мёртвый `text.rs` с 1 МБ).
pub const TEXT_LIMIT: u64 = 8 * 1024 * 1024;

/// Читает текстовый файл и определяет его кодировку.
pub fn read_text_file(path: impl AsRef<Path>, limit: u64) -> Result<TextFile, FsError> {
    read_text_file_as(path, limit, None)
}

/// То же с кодировкой, выбранной человеком (просмотр: кодовая страница Lister держится, пока её
/// не сменить). `None` — автоопределитель; `Some` декодирует ею независимо от того, что он
/// сказал, — чужой текст в неверной кодировке лечится выбором, а не правкой файла. BOM UTF-8 под
/// выбранной `UTF-8` всё равно снимается (иначе в первой строке стоял бы невидимый знак).
/// Двоичность и метка файла считаются так же, как при автоопределении.
pub fn read_text_file_as(
    path: impl AsRef<Path>,
    limit: u64,
    chosen: Option<TextEncoding>,
) -> Result<TextFile, FsError> {
    read_text_impl(path, limit, chosen, false)
}

/// «Только текст» (Lister, `Вид → 1`): прочитать байты как текст там, где автоопределитель видит
/// двоичный файл. NUL и прочие управляющие, кроме таба и перевода строки, выбрасываются (иначе
/// кадр текстового экрана ломался бы), UTF-16 декодируется без строгой проверки. Нужно, чтобы
/// посмотреть заголовок PNG текстом или прочитать UTF-16 без BOM, выбрав кодировку руками.
pub fn read_text_file_forced(
    path: impl AsRef<Path>,
    limit: u64,
    chosen: Option<TextEncoding>,
) -> Result<TextFile, FsError> {
    read_text_impl(path, limit, chosen, true)
}

/// Прочитано не всё? Решается по **трём** числам: сколько было на диске до чтения, сколько
/// прочитано и сколько стало после. Одного «до» мало: файл, выросший между `metadata` и чтением,
/// выглядел бы полным. Числа разложены отдельной функцией, чтобы правило можно
/// было проверить без гонки с файлом.
fn read_is_truncated(read: usize, before: u64, after: u64, limit: u64) -> bool {
    let read = read as u64;
    read > limit || before > limit || before > read || after > read
}

/// То же чтение, но с отменой и репортом прогресса: нужно открытию правки в очереди,
/// где «Остановить» обязан прерывать чтение, а не обещать и не делать.
pub fn read_text_file_controlled(
    path: impl AsRef<Path>,
    limit: u64,
    control: &dyn crate::ops::Control,
) -> Result<TextFile, FsError> {
    read_text_impl_with(path.as_ref(), limit, None, false, Some(control), || {})
}

fn read_text_impl(
    path: impl AsRef<Path>,
    limit: u64,
    chosen: Option<TextEncoding>,
    force: bool,
) -> Result<TextFile, FsError> {
    read_text_impl_with(path.as_ref(), limit, chosen, force, None, || {})
}

fn read_text_impl_with(
    path: &Path,
    limit: u64,
    chosen: Option<TextEncoding>,
    force: bool,
    control: Option<&dyn crate::ops::Control>,
    after_read: impl FnOnce(),
) -> Result<TextFile, FsError> {
    let path = path.to_path_buf();
    // Linux закрепляет обычный файл до чтения: подменённый FIFO не блокирует F3/F4.
    // Для ссылок helper сначала разрешает путь; на других ОС остаётся гонка открытия.
    let file = crate::ops::open_regular_for_copy(&path)?;
    let metadata = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, &path))?;
    let before = crate::ops::snapshot_from_metadata(&path, &metadata);
    if let Some(control) = control {
        control.start_file(&path, metadata.len());
    }
    let mut bytes = Vec::new();
    // Читаем на байт больше предела: иначе «усечено» решается только по метаданным, снятым
    // **до** чтения. Файл, выросший в этом промежутке, давал полный по виду буфер, в котором
    // лежало начало, — и «Сохранить как…» делал неполную копию, ничего не сказав.
    // `&File` тоже читается: файл нужен после чтения, чтобы спросить его размер.
    // Чтение — кусками: с контролем отмена и прогресс видны внутри файла, а не только после.
    {
        let mut limited = (&file).take(limit.saturating_add(1));
        let mut chunk = [0u8; 64 * 1024];
        loop {
            if let Some(control) = control {
                if control.is_cancelled() {
                    return Err(FsError::Canceled);
                }
            }
            let read = limited
                .read(&mut chunk)
                .map_err(|error| FsError::from_io(&error, &path))?;
            if read == 0 {
                break;
            }
            if let Some(control) = control {
                control.add_bytes(read as u64);
            }
            bytes.extend_from_slice(&chunk[..read]);
        }
    }
    after_read();
    let after = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, &path))?;
    let current =
        std::fs::metadata(&path).map_err(|_| FsError::ChangedOnDisk { path: path.clone() })?;
    // Метка, размер и байты должны относиться к одному открытому объекту. Подмена имени
    // или обычная правка во время чтения — отказ, а не буфер для дальнейшего сохранения.
    if !before.same_element(&crate::ops::snapshot_from_metadata(&path, &after))
        || !before.same_element(&crate::ops::snapshot_from_metadata(&path, &current))
    {
        return Err(FsError::ChangedOnDisk { path });
    }
    let limited = usize::try_from(limit).unwrap_or(usize::MAX);
    let truncated = read_is_truncated(bytes.len(), metadata.len(), after.len(), limit);
    if bytes.len() > limited {
        bytes.truncate(limited);
    }
    let encoding = match chosen {
        Some(TextEncoding::Utf8) if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) => TextEncoding::Utf8Bom,
        Some(encoding) => encoding,
        None => detect_encoding(&bytes),
    };
    if !force && is_binary(&bytes, encoding) {
        return Err(FsError::NotText { path });
    }

    // UTF-8, объявленный BOM (или выбранный человеком), обязан быть настоящим UTF-8:
    // `from_utf8_lossy` превратил бы неверный байт в `U+FFFD`, и сохранить файл обратно
    // тем же содержимым было бы уже нельзя. Файл, который показывают как «байты»
    // (`force`, `F3`), потерь не несёт — там текст не пишется.
    if !force
        && !truncated
        && matches!(encoding, TextEncoding::Utf8 | TextEncoding::Utf8Bom)
        && std::str::from_utf8(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes)).is_err()
    {
        return Err(FsError::NotText { path });
    }

    if !force && encoding.is_utf16() && !truncated {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| {
                if encoding == TextEncoding::Utf16Le {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect();
        if bytes.len() % 2 != 0 || String::from_utf16(&units).is_err() {
            return Err(FsError::Io {
                path: Some(path),
                message: "invalid UTF-16; refusing lossy editing".to_string(),
            });
        }
    }
    let decoded = decode_bytes(&bytes, encoding);
    let decoded = if force {
        decoded
            .chars()
            .filter(|c| matches!(c, '\n' | '\r' | '\t') || !c.is_control())
            .collect()
    } else {
        decoded
    };
    Ok(TextFile {
        text: normalize_newlines(&decoded),
        encoding,
        line_ending: LineEnding::detect(&decoded),
        mixed: mixed_newlines(&decoded),
        eols: line_endings(&decoded),
        bytes,
        stamp: stamp_of(&metadata),
        size: metadata.len(),
        truncated,
    })
}

/// Записывает текст с сохранением кодировки и концов строк. Обычная замена оставляет
/// прежнюю версию в резерве и публикует новую без замены; между действиями имя отсутствует.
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
/// резервированием и повторно по резервному имени. Сверка и перенос не атомарны; при расхождении
/// после резервирования нужна ручная проверка названных путей. `None` — подтверждённая перезапись.
pub fn write_text_file_checked(
    path: impl AsRef<Path>,
    text: &str,
    encoding: TextEncoding,
    line_ending: LineEnding,
    expected: Option<u64>,
) -> Result<WrittenText, FsError> {
    let bytes = encode_text(text, encoding, line_ending).ok_or_else(|| FsError::Io {
        path: None,
        message: format!("cannot encode text as {}", encoding.label()),
    })?;
    let eols = line_endings(&line_ending.apply(text));
    publish_text(path, bytes, eols, expected)
}

/// Запись **нового** файла: занятое имя — отказ, и решает это публикация, а не `exists()` до неё.
///
/// Прежде «Сохранить как…» проверяло имя и звало обычную запись с `expected = None`. Файл, появившийся
/// между проверкой и записью, считался «существующим назначением» и заменялся без вопроса — то есть
/// «сохранить копию» тихо стирало чужое.
pub fn write_text_file_new(
    path: impl AsRef<Path>,
    text: &str,
    encoding: TextEncoding,
    line_ending: LineEnding,
) -> Result<WrittenText, FsError> {
    write_text_file_new_with(
        path,
        text,
        encoding,
        line_ending,
        crate::ops::publish_without_overwrite,
    )
}

fn write_text_file_new_with(
    path: impl AsRef<Path>,
    text: &str,
    encoding: TextEncoding,
    line_ending: LineEnding,
    publish: impl FnOnce(&Path, &Path) -> Result<crate::ops::Publication, FsError>,
) -> Result<WrittenText, FsError> {
    let bytes = encode_text(text, encoding, line_ending).ok_or_else(|| FsError::Io {
        path: None,
        message: format!("cannot encode text as {}", encoding.label()),
    })?;
    let eols = line_endings(&line_ending.apply(text));
    let path = path.as_ref().to_path_buf();
    let warnings = write_bytes_new_using(&path, &bytes, |_| {}, publish)?;
    let stamp =
        file_stamp(&path).map_err(|error| after_publication_error(error, &path, &warnings))?;
    Ok(WrittenText {
        stamp,
        bytes,
        eols,
        mixed: false,
        warnings,
    })
}

/// Запись «как было»: у каждой строки остаётся её собственный конец — тот, что был в файле.
/// `eols` — концы строк файла по номерам строк (то, что вернуло чтение), `fallback` — для
/// строк, которых в файле не было (их дописали). Так смешанный файл остаётся смешанным,
/// а не превращается в один стиль без спроса.
pub fn write_text_file_keeping_eols(
    path: impl AsRef<Path>,
    text: &str,
    encoding: TextEncoding,
    eols: &[LineEnding],
    fallback: LineEnding,
    expected: Option<u64>,
) -> Result<WrittenText, FsError> {
    let (ended, written_eols) = end_lines(text, eols, fallback);
    let bytes = encode_raw(&ended, encoding).ok_or_else(|| FsError::Io {
        path: None,
        message: format!("cannot encode text as {}", encoding.label()),
    })?;
    publish_text(path, bytes, written_eols, expected)
}

/// «Сохранить как…» для файла со смешанными концами строк: копия получает **ту же карту** концов
/// строк, что у исходника. Обычная `F2` для смешанного файла спрашивает («оставить как было» /
/// «привести к LF»), а «Сохранить как…» молча приводила копию к одному стилю — то есть байты копии
/// отличались от байтов файла, из которого её сделали. Имя занимается так же, как
/// в `write_text_file_new`: решает публикация, а не проверка.
pub fn write_text_file_new_keeping_eols(
    path: impl AsRef<Path>,
    text: &str,
    encoding: TextEncoding,
    eols: &[LineEnding],
    fallback: LineEnding,
) -> Result<WrittenText, FsError> {
    write_text_file_new_keeping_eols_with(
        path,
        text,
        encoding,
        eols,
        fallback,
        crate::ops::publish_without_overwrite,
    )
}

fn write_text_file_new_keeping_eols_with(
    path: impl AsRef<Path>,
    text: &str,
    encoding: TextEncoding,
    eols: &[LineEnding],
    fallback: LineEnding,
    publish: impl FnOnce(&Path, &Path) -> Result<crate::ops::Publication, FsError>,
) -> Result<WrittenText, FsError> {
    let (ended, written_eols) = end_lines(text, eols, fallback);
    let bytes = encode_raw(&ended, encoding).ok_or_else(|| FsError::Io {
        path: None,
        message: format!("cannot encode text as {}", encoding.label()),
    })?;
    let path = path.as_ref().to_path_buf();
    let warnings = write_bytes_new_using(&path, &bytes, |_| {}, publish)?;
    let metadata = std::fs::metadata(&path).map_err(|error| {
        after_publication_error(FsError::from_io(&error, &path), &path, &warnings)
    })?;
    Ok(WrittenText {
        stamp: stamp_of(&metadata),
        mixed: written_eols.windows(2).any(|pair| pair[0] != pair[1]),
        eols: written_eols,
        bytes,
        warnings,
    })
}

/// Подставляет каждому переводу строки его собственный конец: возвращает готовый текст и
/// список концов по номерам строк (его же возьмёт окно после записи).
pub fn end_lines(
    text: &str,
    eols: &[LineEnding],
    fallback: LineEnding,
) -> (String, Vec<LineEnding>) {
    let mut ended = String::with_capacity(text.len() + text.len() / 8);
    let mut written = Vec::new();
    for (index, line) in text.split('\n').enumerate() {
        // Последний кусок после `\n` — не строка, а её отсутствие: конец строки ему не нужен.
        if index > 0 {
            let eol = eols.get(written.len()).copied().unwrap_or(fallback);
            ended.push_str(eol.text());
            written.push(eol);
        }
        ended.push_str(line);
    }
    (ended, written)
}

fn publish_text(
    path: impl AsRef<Path>,
    bytes: Vec<u8>,
    eols: Vec<LineEnding>,
    expected: Option<u64>,
) -> Result<WrittenText, FsError> {
    let path = path.as_ref().to_path_buf();
    let warnings = write_bytes_atomically_checked(&path, &bytes, expected)?.warnings();
    let metadata = std::fs::metadata(&path).map_err(|error| {
        after_publication_error(FsError::from_io(&error, &path), &path, &warnings)
    })?;
    Ok(WrittenText {
        stamp: stamp_of(&metadata),
        bytes,
        mixed: eols.windows(2).any(|pair| pair[0] != pair[1]),
        eols,
        warnings,
    })
}

/// После успешной публикации отказ чтения метаданных не означает, что файла не появилось.
fn after_publication_error(error: FsError, path: &Path, warnings: &[String]) -> FsError {
    FsError::Io {
        path: Some(path.to_path_buf()),
        message: format!(
            "публикация выполнена, но проверить результат не удалось ({error}); проверьте назначение {}{}",
            path.display(),
            if warnings.is_empty() {
                String::new()
            } else {
                format!("; {}", warnings.join("; "))
            }
        ),
    }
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
    let mut file = crate::ops::open_regular_for_copy(&path)?;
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

/// То же, но без права терять байты: если выбранная кодировка не описывает содержимое, — отказ.
///
/// `from_utf8_lossy` превращает невалидный байт в `U+FFFD`, и обратная запись даёт **другие байты**:
/// `caf E9` становится `caf EF BF BD`. При открытии такой файл уже отклоняется, но смена кодировки в
/// открытом окне шла через мягкий разбор и портила текст при первом же `F2`.
pub fn decode_file_bytes_strict(bytes: &[u8], encoding: TextEncoding) -> Result<String, FsError> {
    let clean = match encoding {
        TextEncoding::Utf8 => std::str::from_utf8(bytes).is_ok(),
        TextEncoding::Utf8Bom => {
            std::str::from_utf8(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)).is_ok()
        }
        TextEncoding::Utf16Le => utf16_has_no_lone_surrogates(bytes, true),
        TextEncoding::Utf16Be => utf16_has_no_lone_surrogates(bytes, false),
        other => other
            .codec()
            .map(|codec| !codec.decode_without_bom_handling(bytes).1)
            .unwrap_or(false),
    };
    if !clean {
        return Err(FsError::Io {
            path: None,
            message: format!(
                "байты не читаются как {}: текст остался бы испорченным",
                encoding.label()
            ),
        });
    }
    Ok(normalize_newlines(&decode_bytes(bytes, encoding)))
}

/// Нечётная длина или одиночный суррогат — байты не UTF-16 в указанном порядке.
fn utf16_has_no_lone_surrogates(bytes: &[u8], little_endian: bool) -> bool {
    let (chunks, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return false;
    }
    let units: Vec<u16> = chunks
        .iter()
        .map(|chunk| {
            if little_endian {
                u16::from_le_bytes([chunk[0], chunk[1]])
            } else {
                u16::from_be_bytes([chunk[0], chunk[1]])
            }
        })
        .collect();
    String::from_utf16(&units).is_ok()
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
    encode_raw(&line_ending.apply(text), encoding)
}

/// Кодирование без трогания концов строк: текст уже с теми концами, какие нужны.
fn encode_raw(text: &str, encoding: TextEncoding) -> Option<Vec<u8>> {
    match encoding {
        TextEncoding::Utf8 => Some(text.as_bytes().to_vec()),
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

/// Чем кончилась запись файла правки: чем именно опубликованы байты.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Published {
    /// Новый файл опубликован из временного имени без замены.
    Renamed,
    /// Прежнее назначение оставлено в резерве; его имя могло быть подменено.
    Replaced(PathBuf),
    /// Запись через тот же inode: жёсткие ссылки, xattr и владелец на месте. Не атомарна: сбой посреди
    /// записи оставляет файл недописанным, поэтому выбирается только там, где замена имени хуже.
    /// Внутри — резерв прежней версии, который остался (его не удалось убрать или имя подменили).
    InPlace(PathBuf),
    /// То же, но резерв прежней версии убран после успешной проверки: рядом с файлом ничего не
    /// осталось.
    InPlaceClean,
    /// Опубликовано через жёсткую ссылку; временное имя осталось и могло быть подменено.
    Linked(PathBuf),
}

impl Published {
    fn warnings(self) -> Vec<String> {
        match self {
            Self::Linked(path) => vec![crate::ops::retained_temporary_note(&path)],
            Self::Replaced(path) => vec![format!(
                "файл записан; проверьте резервное имя {} (оно могло быть подменено и содержать прежние данные)",
                path.display()
            )],
            Self::InPlace(path) => vec![format!(
                "файл записан; проверьте резервное имя {} (оно могло быть подменено и содержать прежние данные)",
                path.display()
            )],
            Self::Renamed | Self::InPlaceClean => Vec::new(),
        }
    }
}

/// Запись через временную часть и два переноса без замены: прежнее назначение остаётся в резерве.
/// Проверка перед резервированием и повторная проверка резерва уменьшают риск затирания, но не
/// связывают пути с атомарной проверкой идентичности. Между переносами назначение отсутствует.
///
/// Два отступления от замены имени — оба ради того, чтобы правка не теряла то, что принадлежит файлу:
/// * на Unix у файла с жёсткими ссылками (`nlink > 1`) замена имени оставила бы остальные имена со
///   старым содержимым молча, поэтому такой файл пишется на месте (`Published::InPlace`);
/// * файла на диске нет, а человек уже ответил «Заменить на диске» (`expected == None`): запись создаёт
///   файл заново в его каталоге вместо `not-found` — иначе текст из буфера сохранить нечем вообще.
///   Висящая ссылка под этим именем файлом не заменяется: это отказ, а не догадка.
fn write_bytes_atomically_checked(
    path: &Path,
    contents: &[u8],
    expected: Option<u64>,
) -> Result<Published, FsError> {
    write_bytes_atomically_checked_with(path, contents, expected, |_| {})
}

// Тестовый шов: изменение после записи части, но до проверки назначения.
fn write_bytes_atomically_checked_with(
    path: &Path,
    contents: &[u8],
    expected: Option<u64>,
    after_fill: impl FnOnce(&Path),
) -> Result<Published, FsError> {
    write_bytes_atomically_checked_hooks(path, contents, expected, after_fill, |_, _| {}, |_, _| {})
}

fn write_bytes_atomically_checked_hooks(
    path: &Path,
    contents: &[u8],
    expected: Option<u64>,
    after_fill: impl FnOnce(&Path),
    before_backup: impl FnOnce(&Path, &Path),
    after_backup: impl FnOnce(&Path, &Path),
) -> Result<Published, FsError> {
    write_bytes_atomically_checked_using(
        path,
        contents,
        expected,
        after_fill,
        before_backup,
        after_backup,
        crate::ops::atomic_rename_no_replace,
    )
}

fn write_bytes_atomically_checked_using(
    path: &Path,
    contents: &[u8],
    expected: Option<u64>,
    after_fill: impl FnOnce(&Path),
    before_backup: impl FnOnce(&Path, &Path),
    after_backup: impl FnOnce(&Path, &Path),
    mut rename: impl FnMut(&Path, &Path) -> Option<std::io::Result<()>>,
) -> Result<Published, FsError> {
    let given_parent = path.parent().ok_or_else(|| FsError::Io {
        path: Some(path.to_path_buf()),
        message: "у файла нет каталога".to_string(),
    })?;
    // Resolve an existing symlink: saving edits its target, not the link itself.
    let resolved = match dunce::canonicalize(path) {
        Ok(resolved) => resolved,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && expected.is_none()
                && std::fs::symlink_metadata(path).is_err() =>
        {
            return recreate_missing(path, given_parent, contents);
        }
        Err(error) => return Err(FsError::from_io(&error, path)),
    };
    let path = resolved.as_path();
    let parent = path.parent().unwrap_or(given_parent);
    let metadata = std::fs::metadata(path).map_err(|e| FsError::from_io(&e, path))?;

    if hard_linked(&metadata) {
        if let Some(expected) = expected {
            // Та же сверка, что и перед `rename`: чужую правку не затираем и на месте.
            if file_content_hash(path)? != expected {
                return Err(FsError::ChangedOnDisk {
                    path: path.to_path_buf(),
                });
            }
        }
        return write_in_place(path, contents, expected);
    }

    let target_shot = crate::ops::snapshot_from_metadata(path, &metadata);
    let (temporary, mut file) = create_temporary(parent, path)?;
    let result = (|| -> Result<crate::ops::Snapshot, FsError> {
        fill_temporary(&mut file, contents, Some(&metadata.permissions()), path)?;
        let before_close = temporary_snapshot(&file, &temporary)?;
        drop(file);
        let written = crate::ops::snapshot_closed(&temporary, &before_close)?;
        after_fill(&temporary);
        if let Some(expected) = expected {
            // Свёртку считаем по диску, а не по прочитанным ранее байтам:
            // вопрос ровно в том, что лежит там сейчас.
            if file_content_hash(path)? != expected {
                return Err(FsError::ChangedOnDisk {
                    path: path.to_path_buf(),
                });
            }
        }
        if !written.still_same() {
            return Err(FsError::ElementChanged {
                path: temporary.clone(),
            });
        }
        Ok(written)
    })();
    let written = match result {
        Ok(written) => written,
        Err(error) => {
            return Err(FsError::WithTemporary {
                cause: Box::new(error),
                temporary,
            });
        }
    };
    let backup = crate::ops::backup_path(parent);
    before_backup(path, &backup);
    let failed = |reason: String| FsError::Io {
        path: Some(path.to_path_buf()),
        message: format!(
            "сохранение не завершено ({reason}); проверьте назначение {} и резервное имя {} (имена могли быть подменены; автоматического восстановления нет)",
            path.display(),
            backup.display()
        ),
    };
    let reserve = rename(path, &backup);
    match reserve {
        Some(Ok(())) => {},
        Some(Err(error)) => return Err(FsError::WithTemporary {
            cause: Box::new(FsError::Io { path: Some(path.to_path_buf()), message: format!("не удалось перенести назначение в резерв без замены ({error}); проверьте назначение {} и резервное имя {}", path.display(), backup.display()) }),
            temporary,
        }),
        None => return Err(FsError::WithTemporary {
            cause: Box::new(FsError::Io { path: Some(path.to_path_buf()), message: "безопасное сохранение существующего файла недоступно: нет атомарного переноса без замены; назначение не снималось".to_string() }),
            temporary,
        }),
    }
    after_backup(path, &backup);
    // Даже force не разрешает заменить подставленный каталог, ссылку или специальный файл.
    // Сверка резерва не атомарна с публикацией и не доказывает, что имя не подменили позже.
    let checked = (|| -> Result<(), String> {
        let meta = std::fs::symlink_metadata(&backup).map_err(|e| e.to_string())?;
        if !meta.file_type().is_file() {
            return Err("резерв не является обычным файлом".to_string());
        }
        if !target_shot.same_element(&crate::ops::snapshot_from_metadata(&backup, &meta)) {
            return Err("резерв не совпадает с выбранным назначением".to_string());
        }
        if !written.still_same() {
            return Err("временная часть изменилась".to_string());
        }
        if let Some(expected) = expected {
            let current = file_content_hash(&backup).map_err(|e| e.to_string())?;
            if current != expected {
                return Err("содержимое назначения изменилось до резервирования".to_string());
            }
        }
        Ok(())
    })();
    if let Err(reason) = checked {
        return Err(FsError::WithTemporary {
            cause: Box::new(failed(reason)),
            temporary,
        });
    }
    match rename(&temporary, path) {
        Some(Ok(())) => {
            if crate::ops::verify_published(&written, path, &[]).is_err() {
                return Err(FsError::WithTemporary { cause: Box::new(failed("публикация выполнена, но назначение не совпало с записанной частью или не проверено".to_string())), temporary });
            }
            // Новая версия на месте и проверена: резерв прежней убираем (тем же сверенным именем).
            match crate::ops::forget_backup(&backup, &target_shot) {
                None => Ok(Published::Renamed),
                Some(_) => Ok(Published::Replaced(backup)),
            }
        }
        Some(Err(error)) => Err(FsError::WithTemporary {
            cause: Box::new(failed(error.to_string())),
            temporary,
        }),
        None => Err(FsError::WithTemporary {
            cause: Box::new(failed("атомарная публикация недоступна".to_string())),
            temporary,
        }),
    }
}

/// Публикация **нового** файла: `.tn-part-*` → сброс → `rename` без замены. Имя, занятое кем-то за
/// время записи, даёт `already-exists`, а не тихую подмену. Нужен только Unix-тестам с подменой
/// временной части (на Windows подмена делается иначе).
#[cfg(all(test, unix))]
fn write_bytes_new_with(
    path: &Path,
    contents: &[u8],
    after_fill: impl FnOnce(&Path),
) -> Result<Vec<String>, FsError> {
    write_bytes_new_using(
        path,
        contents,
        after_fill,
        crate::ops::publish_without_overwrite,
    )
}

fn write_bytes_new_using(
    path: &Path,
    contents: &[u8],
    after_fill: impl FnOnce(&Path),
    publish: impl FnOnce(&Path, &Path) -> Result<crate::ops::Publication, FsError>,
) -> Result<Vec<String>, FsError> {
    let parent = path.parent().ok_or_else(|| FsError::Io {
        path: Some(path.to_path_buf()),
        message: "у файла нет каталога".to_string(),
    })?;
    std::fs::create_dir_all(parent).map_err(|error| FsError::from_io(&error, parent))?;
    let (temporary, mut file) = create_temporary(parent, path)?;
    let result = (|| {
        // Прав у нового файла взять неоткуда: `create_temporary` ставит 0600 — закрытый по умолчанию.
        fill_temporary(&mut file, contents, None, path)?;
        let before_close = temporary_snapshot(&file, &temporary)?;
        drop(file);
        let written = crate::ops::snapshot_closed(&temporary, &before_close)?;
        after_fill(&temporary);
        check_new_target_and_temporary(path, &written)?;
        let publication = publish(&temporary, path)?;
        crate::ops::verify_published(&written, path, &publication.clone().notes())?;
        Ok(publication)
    })();
    result
        .map(|published| published.notes())
        .map_err(|error| FsError::WithTemporary {
            cause: Box::new(error),
            temporary,
        })
}

/// Файл удалён снаружи; после подтверждения «Заменить на диске»: тот же путь — временно, затем `rename`.
/// Права взять неоткуда (файла нет), поэтому новый файл получает 0600 — закрытый, пока человек сам
/// не откроет его: это лучше, чем оставить сохранённый текст доступным всем.
fn recreate_missing(path: &Path, parent: &Path, contents: &[u8]) -> Result<Published, FsError> {
    recreate_missing_with(path, parent, contents, |_| {})
}

fn recreate_missing_with(
    path: &Path,
    parent: &Path,
    contents: &[u8],
    after_fill: impl FnOnce(&Path),
) -> Result<Published, FsError> {
    recreate_missing_using(
        path,
        parent,
        contents,
        after_fill,
        crate::ops::publish_without_overwrite,
    )
}

fn recreate_missing_using(
    path: &Path,
    parent: &Path,
    contents: &[u8],
    after_fill: impl FnOnce(&Path),
    publish: impl FnOnce(&Path, &Path) -> Result<crate::ops::Publication, FsError>,
) -> Result<Published, FsError> {
    let path = path.to_path_buf();
    let (temporary, mut file) = create_temporary(parent, &path)?;
    let result = (|| {
        fill_temporary(&mut file, contents, None, &path)?;
        let before_close = temporary_snapshot(&file, &temporary)?;
        drop(file);
        let written = crate::ops::snapshot_closed(&temporary, &before_close)?;
        after_fill(&temporary);
        check_new_target_and_temporary(&path, &written)?;
        // Без замены: занятое имя — отказ, чужое остаётся целым.
        let publication = publish(&temporary, &path)?;
        crate::ops::verify_published(&written, &path, &publication.clone().notes())?;
        Ok(publication)
    })();
    match result {
        Ok(crate::ops::Publication::Renamed) => Ok(Published::Renamed),
        Ok(crate::ops::Publication::Linked(name)) => Ok(Published::Linked(name)),
        Err(error) => Err(FsError::WithTemporary {
            cause: Box::new(error),
            temporary,
        }),
    }
}

/// Снимок созданного открытого файла, а не того, что могло появиться под его именем.
fn temporary_snapshot(file: &std::fs::File, path: &Path) -> Result<crate::ops::Snapshot, FsError> {
    let metadata = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    Ok(crate::ops::snapshot_from_metadata(path, &metadata))
}

fn check_new_target_and_temporary(
    target: &Path,
    written: &crate::ops::Snapshot,
) -> Result<(), FsError> {
    match std::fs::symlink_metadata(target) {
        Ok(_) => {
            return Err(FsError::AlreadyExists {
                path: target.to_path_buf(),
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(FsError::from_io(&error, target)),
    }
    if !written.still_same() {
        return Err(FsError::ElementChanged {
            path: written.path.clone(),
        });
    }
    Ok(())
}

/// Больше одного имени у файла (Unix): замена inode разъединила бы имена молча.
#[cfg(unix)]
fn hard_linked(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.nlink() > 1
}

/// На Windows число имён `std` не отдаёт; замена имени остаётся единственным путём.
#[cfg(not(unix))]
fn hard_linked(_metadata: &std::fs::Metadata) -> bool {
    false
}

/// Запись на месте сохраняет все жёсткие ссылки. Перед ней отдельно сохраняем старые байты:
/// ошибка или падение в середине записи иначе испортят все имена одного inode.
fn write_in_place(
    path: &Path,
    contents: &[u8],
    expected: Option<u64>,
) -> Result<Published, FsError> {
    write_in_place_with(path, contents, expected, |file, contents| {
        use std::io::Write;
        file.write_all(contents)?;
        file.set_len(contents.len() as u64)?;
        file.sync_all()
    })
}

#[cfg(not(target_os = "linux"))]
fn write_in_place_with<F>(
    _path: &Path,
    _contents: &[u8],
    _expected: Option<u64>,
    _write: F,
) -> Result<Published, FsError>
where
    F: FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
{
    Err(FsError::Unsupported {
        what: "безопасная запись файла с жёсткими ссылками на этой ОС недоступна",
    })
}

#[cfg(target_os = "linux")]
fn write_in_place_with<F>(
    path: &Path,
    contents: &[u8],
    expected: Option<u64>,
    write: F,
) -> Result<Published, FsError>
where
    F: FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
{
    write_in_place_with_hooks(path, contents, expected, || {}, write)
}

#[cfg(target_os = "linux")]
fn write_in_place_with_hooks<F>(
    path: &Path,
    contents: &[u8],
    expected: Option<u64>,
    before_write_open: impl FnOnce(),
    write: F,
) -> Result<Published, FsError>
where
    F: FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
{
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap_or(Path::new("."));
    let before = crate::ops::snapshot(path)?;
    let mut input = crate::ops::open_regular_snapshot_read(&before)?;
    let mut spare = None;
    for _ in 0..64 {
        let name = format!(
            ".tn-backup-{}-edit-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let candidate = parent.join(name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                spare = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(FsError::from_io(&error, &candidate)),
        }
    }
    let Some((backup, mut saved)) = spare else {
        return Err(FsError::Io {
            path: Some(path.to_path_buf()),
            message: "не удалось создать резерв перед записью".to_string(),
        });
    };
    let saved_result = std::io::copy(&mut input, &mut saved)
        .and_then(|_| saved.flush())
        .and_then(|()| saved.sync_all());
    drop(input);
    if let Err(error) = saved_result {
        // Даже неполный резерв не удаляем вслепую; он назван и исходник ещё не меняли.
        return Err(FsError::Io {
            path: Some(backup.clone()),
            message: format!(
                "резерв не записан полностью ({error}); исходник не изменён, проверьте {}",
                backup.display()
            ),
        });
    }
    // Снимок именно созданного дескриптора, а не любого файла, оказавшегося по имени резерва.
    let backup_meta = saved.metadata().map_err(|error| FsError::Io {
        path: Some(backup.clone()),
        message: format!(
            "не удалось проверить резерв ({error}); исходник не изменён, проверьте {}",
            backup.display()
        ),
    })?;
    let backup_shot = crate::ops::snapshot_from_metadata(&backup, &backup_meta);
    drop(saved);
    #[cfg(unix)]
    if let Err(error) = std::fs::File::open(parent).and_then(|dir| dir.sync_all()) {
        return Err(FsError::Io {
            path: Some(backup.clone()),
            message: format!(
                "не удалось сбросить каталог резерва ({error}); исходник не изменён, проверьте {}",
                backup.display()
            ),
        });
    }
    // Проверка после создания резерва: при изменении не затираем новую версию, а резерв называем.
    let same_bytes = crate::ops::equal_file_bytes(path, &backup, &crate::ops::CancelToken::new());
    let expected_matches =
        expected.is_none_or(|hash| file_content_hash(path).is_ok_and(|current| current == hash));
    if !before.still_same()
        || !backup_shot.still_same()
        || !matches!(same_bytes, Ok(true))
        || !expected_matches
    {
        return Err(FsError::Io {
            path: Some(backup.clone()),
            message: format!(
                "источник изменился или не читается; запись отменена, проверьте резерв {}",
                backup.display()
            ),
        });
    }
    before_write_open();
    if !backup_shot.still_same() {
        return Err(FsError::Io {
            path: Some(backup.clone()),
            message: format!(
                "резервное имя изменилось; запись отменена, проверьте {}",
                backup.display()
            ),
        });
    }
    let mut output =
        crate::ops::open_regular_snapshot_write(&before).map_err(|error| FsError::Io {
            path: Some(backup.clone()),
            message: format!(
                "запись отменена: исходник изменился или недоступен ({error}); проверьте резерв {}",
                backup.display()
            ),
        })?;
    if let Err(error) = write(&mut output, contents) {
        return Err(FsError::Io {
            path: Some(backup.clone()),
            message: format!(
                "запись на месте не удалась ({error}); файл и все его жёсткие ссылки могли измениться, старая копия: {}",
                backup.display()
            ),
        });
    }
    // Содержимое и время изменились из-за нашей записи, но само имя обязано по-прежнему
    // указывать на тот же inode. Проверка не атомарна с записью и не защищает от ABA.
    if !crate::ops::snapshot(path)
        .is_ok_and(|after| !after.is_symlink && !after.is_dir && after.id == before.id)
    {
        return Err(FsError::Io {
            path: Some(backup.clone()),
            message: format!(
                "запись выполнена по открытому дескриптору, но путь {} изменился; проверьте файл и резерв {}",
                path.display(),
                backup.display()
            ),
        });
    }
    // Резерв убираем только после успеха и только тот самый файл: имя сверяется со снимком
    // созданного дескриптора. Не сошлось — резерв остаётся и назван, чужие данные не трогаем.
    match crate::ops::forget_backup(&backup, &backup_shot) {
        None => Ok(Published::InPlaceClean),
        Some(_) => Ok(Published::InPlace(backup)),
    }
}

/// Временное имя рядом с целью. Только эксклюзивно (`create_new`): чужое имя с таким же
/// номером не затирается, а берётся следующее. 0600 на Unix — содержимое правки не читает никто,
/// права оригинала переносятся перед публикацией.
fn create_temporary(parent: &Path, context: &Path) -> Result<(PathBuf, std::fs::File), FsError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let temporary = parent.join(format!(
            ".tn-part-{}-edit-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temporary) {
            Ok(file) => return Ok((temporary, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(FsError::from_io(&e, context)),
        }
    }
}

/// Содержимое, права (если есть откуда взять) и сброс на диск — всё во временном имени.
fn fill_temporary(
    file: &mut std::fs::File,
    contents: &[u8],
    permissions: Option<&std::fs::Permissions>,
    context: &Path,
) -> Result<(), FsError> {
    use std::io::Write;
    file.write_all(contents)
        .map_err(|error| FsError::from_io(&error, context))?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions.clone())
            .map_err(|error| FsError::from_io(&error, context))?;
    }
    file.sync_all()
        .map_err(|error| FsError::from_io(&error, context))?;
    Ok(())
}

/// Смешанные концы строк: в тексте есть и `\r\n`, и одиночный `\n` вне его. Один стиль
/// (только `\r\n` или только `\n`) смешанным не считается — тогда признак бесполезен.
/// Концы строк по номерам строк файла: `\r\n` → `CRLF`, одиночный `\n` → `LF`.
/// Хвост после последнего перевода строки строкой не считается — у него нет конца.
pub fn line_endings(text: &str) -> Vec<LineEnding> {
    let bytes = text.as_bytes();
    let mut eols = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => {
                eols.push(LineEnding::Crlf);
                index += 2;
                continue;
            }
            b'\r' => eols.push(LineEnding::Cr),
            b'\n' => eols.push(LineEnding::Lf),
            _ => {}
        }
        index += 1;
    }
    eols
}

pub fn mixed_newlines(text: &str) -> bool {
    count_endings(text)
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .count()
        > 1
}

/// Сколько концов строк каждого стиля. Одна функция на `detect`, `line_endings` и `mixed`:
/// три разбора одних байтов разъезжались молча.
fn count_endings(text: &str) -> [(LineEnding, usize); 3] {
    let mut counts = [
        (LineEnding::Lf, 0),
        (LineEnding::Crlf, 0),
        (LineEnding::Cr, 0),
    ];
    for eol in line_endings(text) {
        match eol {
            LineEnding::Lf => counts[0].1 += 1,
            LineEnding::Crlf => counts[1].1 += 1,
            LineEnding::Cr => counts[2].1 += 1,
        }
    }
    counts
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
    #[test]
    fn text_read_rejects_replacement_after_bytes_were_read() {
        let path = temp_file("read-substituted", b"original");
        let dir = path.parent().unwrap();
        let saved = dir.join("saved.txt");
        let result = super::read_text_impl_with(&path, 1024, None, false, None, || {
            std::fs::rename(&path, &saved).unwrap();
            std::fs::write(&path, b"different content").unwrap();
        });
        assert!(matches!(result, Err(crate::FsError::ChangedOnDisk { .. })));
        assert_eq!(std::fs::read(&saved).unwrap(), b"original");
        assert_eq!(std::fs::read(&path).unwrap(), b"different content");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn controlled_read_reports_bytes_and_honours_cancellation_inside_the_file() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

        struct Gate {
            cancelled: AtomicBool,
            bytes: AtomicU64,
        }
        impl crate::ops::Control for Gate {
            fn is_cancelled(&self) -> bool {
                self.cancelled.load(Ordering::SeqCst)
            }
            fn add_bytes(&self, bytes: u64) {
                self.bytes.fetch_add(bytes, Ordering::SeqCst);
            }
        }

        let path = temp_file("controlled", b"hello controlled world");
        let dir = path.parent().unwrap().to_path_buf();
        let gate = Gate {
            cancelled: AtomicBool::new(false),
            bytes: AtomicU64::new(0),
        };
        let file = super::read_text_file_controlled(&path, 1024, &gate).expect("чтение");
        assert!(file.text.contains("hello controlled world"));
        assert_eq!(
            gate.bytes.load(Ordering::SeqCst),
            22,
            "прочитанные байты доложены пульту"
        );
        gate.cancelled.store(true, Ordering::SeqCst);
        let stopped = super::read_text_file_controlled(&path, 1024, &gate);
        assert!(
            matches!(stopped, Err(crate::FsError::Canceled)),
            "отмена внутри чтения названа: {stopped:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chosen_encoding_wins_over_the_detector_and_keeps_the_rest_of_the_file() {
        // Байты `E9 E8` валидны и в 1251, и в 1252: автоопределитель говорит одно, человек — другое.
        let dir = std::env::temp_dir().join(format!(
            "tn-textfile-chosen-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|passed| passed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("каталог теста");
        let path = dir.join("ambig.txt");
        std::fs::write(&path, [0xE9, 0xE8, b'\r', b'\n']).expect("файл");
        let auto = super::read_text_file(&path, 1 << 20).expect("авто");
        let forced =
            super::read_text_file_as(&path, 1 << 20, Some(super::TextEncoding::Windows1251))
                .expect("выбранная");
        assert_eq!(forced.encoding, super::TextEncoding::Windows1251);
        assert_eq!(forced.text, "йи\n", "декодировано выбранной кодировкой");
        assert_eq!(
            forced.line_ending,
            super::LineEnding::Crlf,
            "концы строк — из файла"
        );
        assert_eq!(
            forced.bytes, auto.bytes,
            "байты те же, меняется только чтение"
        );
        // BOM под выбранной `UTF-8` снимается, а не становится знаком в первой строке.
        let bom = dir.join("bom.txt");
        std::fs::write(&bom, [0xEF, 0xBB, 0xBF, b'a', b'b']).expect("файл с BOM");
        let forced = super::read_text_file_as(&bom, 1 << 20, Some(super::TextEncoding::Utf8))
            .expect("utf-8 с BOM");
        assert_eq!(forced.text, "ab");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_forced_read_shows_a_binary_file_as_text_and_drops_control_bytes() {
        // «Только текст»: NUL делает файл двоичным для автоопределителя, а forced-чтение всё равно
        // отдаёт текст — без NUL и без escape-последовательностей, но с табом.
        let path = temp_file("bin.txt", b"AB\x00CD\x1b[0m\tE\n");
        assert!(matches!(
            super::read_text_file(&path, 1 << 20),
            Err(FsError::NotText { .. })
        ));
        let forced = super::read_text_file_forced(&path, 1 << 20, None).expect("только текст");
        assert_eq!(forced.text, "ABCD[0m\tE\n");
        assert_eq!(forced.size, 12);
        // UTF-16 без BOM: авто видит двоичный, выбранная страница читает как текст.
        let utf16 = temp_file("u16.txt", b"P\x00r\x00i\x00v\x00e\x00t\x00");
        let forced =
            super::read_text_file_forced(&utf16, 1 << 20, Some(super::TextEncoding::Utf16Le))
                .expect("utf-16 le");
        assert_eq!(forced.text, "Privet");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&utf16);
    }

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

    #[cfg(any(target_os = "linux", target_os = "macos"))]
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

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn crlf_survives_a_round_trip() {
        let path = temp_file("crlf.txt", b"one\r\ntwo\r\n");
        let file = read_text_file(&path, 1 << 20).expect("прочитано");
        assert_eq!(file.line_ending, LineEnding::Crlf);
        assert_eq!(file.text, "one\ntwo\n", "в буфере всегда \\n");
        write_text_file(&path, &file.text, file.encoding, file.line_ending).expect("записано");
        assert_eq!(std::fs::read(&path).expect("байты"), b"one\r\ntwo\r\n");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_utf8_bom_is_kept_apart_from_the_text() {
        let path = temp_file("bom.txt", b"\xEF\xBB\xBFhello");
        let file = read_text_file(&path, 1 << 20).expect("прочитано");
        assert_eq!(file.encoding, TextEncoding::Utf8Bom);
        assert_eq!(file.text, "hello");
        write_text_file(&path, &file.text, file.encoding, file.line_ending).expect("записано");
        assert_eq!(std::fs::read(&path).expect("байты"), b"\xEF\xBB\xBFhello");
    }

    /// Смешанные концы строк видны и в тексте, и в файле: по этой метке правка спросит
    /// перед записью, а подпись скажет «CRLF+LF», а не выберет одну половину (`F4-17`).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn mixed_line_endings_are_seen_in_the_text_and_in_the_file() {
        assert!(!mixed_newlines("one\ntwo\n"), "только LF — не смесь");
        assert!(!mixed_newlines("one\r\ntwo\r\n"), "только CRLF — не смесь");
        assert!(
            !mixed_newlines("no line ends at all"),
            "без переводов строк — не смесь"
        );
        assert!(mixed_newlines("one\r\ntwo\n"), "CRLF и LF — смесь");

        let path = temp_file("mixed.txt", b"one\r\ntwo\nthree\r\n");
        let file = read_text_file(&path, 1 << 20).expect("прочитано");
        assert!(file.mixed, "файл со смесью помечен");
        // Текст, как всегда, с `\n`; прежние концы строк помнит карта — по номерам строк.
        assert_eq!(file.text, "one\ntwo\nthree\n");
        assert_eq!(
            file.eols,
            vec![
                super::LineEnding::Crlf,
                super::LineEnding::Lf,
                super::LineEnding::Crlf
            ],
            "концы строк по номерам строк"
        );
        assert!(!file.truncated);

        // Запись «как было» возвращает файл к прежнему виду — смесь остаётся смесью.
        let written = write_text_file_keeping_eols(
            &path,
            &file.text,
            file.encoding,
            &file.eols,
            file.line_ending,
            None,
        )
        .expect("записано");
        assert_eq!(
            std::fs::read(&path).expect("байты"),
            b"one\r\ntwo\nthree\r\n",
            "файл вернулся к прежним концам строк"
        );
        assert!(written.mixed, "смесь осталась смесью");
        assert_eq!(written.eols, file.eols);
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

    #[cfg(any(target_os = "linux", target_os = "macos"))]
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
        assert!(
            leftovers.is_empty(),
            "остались временные файлы: {leftovers:?}"
        );
    }

    #[test]
    fn the_stamp_changes_when_the_file_changes() {
        let path = temp_file("stamp.txt", b"one");
        let before = file_stamp(&path).expect("отпечаток");
        std::fs::write(&path, b"one and more").expect("правка снаружи");
        let after = file_stamp(&path).expect("отпечаток");
        assert_ne!(before, after, "внешняя правка видна по отпечатку");
    }

    /// Аудит 011, A1: замена inode молча разъединяла жёсткие ссылки — второе имя оставалось
    /// со старым содержимым. Файл с `nlink > 1` пишется на месте: оба имени видят правку.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_hard_linked_file_is_written_in_place_so_every_name_sees_the_edit() {
        use std::os::unix::fs::MetadataExt;
        let first = temp_file("linked-a.txt", b"hello\n");
        let dir = first.parent().expect("каталог");
        let second = dir.join("linked-b.txt");
        std::fs::hard_link(&first, &second).expect("жёсткая ссылка");
        let inode_before = std::fs::metadata(&first).expect("метаданные").ino();

        let written = write_text_file(&first, "brave\n", TextEncoding::Utf8, LineEnding::Lf)
            .expect("записано");
        // Резерв прежней версии убран после успеха: рядом с файлом ничего не копится.
        assert!(written.warnings.is_empty(), "{:?}", written.warnings);
        let leftovers: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-"))
            .collect();
        assert!(leftovers.is_empty(), "рядом с файлом пусто: {leftovers:?}");

        assert_eq!(std::fs::read(&first).expect("байты"), b"brave\n");
        assert_eq!(
            std::fs::read(&second).expect("байты второго имени"),
            b"brave\n",
            "второе имя осталось со старым содержимым — ссылка разъединена"
        );
        assert_eq!(
            std::fs::metadata(&first).expect("метаданные").ino(),
            inode_before,
            "inode заменён"
        );
        assert_eq!(
            std::fs::metadata(&first).expect("метаданные").nlink(),
            2,
            "ссылка потеряна"
        );
    }

    /// путь «на месте» не заменяет inode. Резерв создаётся отдельно и после успеха
    /// остаётся и называется; сбой посередине всё ещё может оставить исходные имена недописанными.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_in_place_save_of_a_hard_linked_file_publishes_nothing_so_a_crash_could_leave_half() {
        let first = temp_file("linked-half.txt", b"hello\n");
        let dir = first.parent().expect("каталог").to_path_buf();
        let second = dir.join("linked-half-b.txt");
        std::fs::hard_link(&first, &second).expect("жёсткая ссылка");

        let published =
            write_bytes_atomically_checked(&first, b"brave new world\n", None).expect("записано");

        assert_eq!(
            published,
            Published::InPlaceClean,
            "резерв убран после успеха"
        );
        assert!(published.clone().warnings().is_empty());
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .expect("каталог")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "недописанных временных файлов после успеха нет: {leftovers:?}"
        );
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            std::fs::metadata(&second).expect("метаданные").nlink(),
            2,
            "оба имени на месте"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_successful_in_place_write_does_not_remove_a_substituted_backup() {
        use std::io::Write;
        use std::os::unix::fs::symlink;
        let first = temp_file("in-place-substitution.txt", b"old");
        let dir = first.parent().unwrap().to_path_buf();
        let second = dir.join("other-link");
        let foreign = dir.join("foreign");
        std::fs::hard_link(&first, &second).unwrap();
        std::fs::write(&foreign, b"foreign").unwrap();
        let mut substituted = None;
        let published = write_in_place_with(&first, b"new", None, |file, bytes| {
            file.write_all(bytes)?;
            file.set_len(bytes.len() as u64)?;
            let backup = std::fs::read_dir(&dir)?
                .map(|e| e.unwrap().path())
                .find(|p| {
                    p.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(".tn-backup-")
                })
                .unwrap();
            std::fs::rename(&backup, dir.join("old-backup"))?;
            symlink(&foreign, &backup)?;
            substituted = Some(backup);
            Ok(())
        })
        .unwrap();
        let backup = substituted.unwrap();
        assert_eq!(published, Published::InPlace(backup.clone()));
        assert!(
            std::fs::symlink_metadata(&backup)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert_eq!(std::fs::read(dir.join("old-backup")).unwrap(), b"old");
        assert_eq!(std::fs::read(&second).unwrap(), b"new");
        assert!(published.warnings()[0].contains(&backup.display().to_string()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn in_place_save_refuses_a_replaced_path_before_opening_for_write() {
        use std::os::unix::fs::symlink;
        for replacement in ["symlink", "fifo", "file"] {
            let first = temp_file("linked-before-open.txt", b"old");
            let dir = first.parent().unwrap();
            let second = dir.join("other-link");
            let foreign = dir.join("foreign");
            std::fs::hard_link(&first, &second).unwrap();
            std::fs::write(&foreign, b"foreign").unwrap();
            let error = super::write_in_place_with_hooks(
                &first,
                b"new",
                None,
                || {
                    std::fs::rename(&first, dir.join("renamed-original")).unwrap();
                    match replacement {
                        "symlink" => symlink(&foreign, &first).unwrap(),
                        "fifo" => rustix::fs::mkfifoat(
                            rustix::fs::CWD,
                            &first,
                            rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
                        )
                        .unwrap(),
                        _ => std::fs::write(&first, b"other").unwrap(),
                    }
                },
                |_, _| panic!("подменённый путь нельзя открывать для записи"),
            )
            .unwrap_err();
            assert!(error.wire().contains("запись отменена"));
            assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
            assert_eq!(std::fs::read(&second).unwrap(), b"old");
            assert_eq!(std::fs::read(error.path().unwrap()).unwrap(), b"old");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn in_place_save_refuses_a_replaced_backup_even_if_its_bytes_match() {
        let first = temp_file("linked-backup-replaced.txt", b"old");
        let dir = first.parent().unwrap();
        let second = dir.join("other-link");
        std::fs::hard_link(&first, &second).unwrap();
        let error = super::write_in_place_with_hooks(
            &first,
            b"new",
            None,
            || {
                let backup = std::fs::read_dir(dir)
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| {
                        p.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".tn-backup-")
                    })
                    .unwrap();
                std::fs::rename(&backup, dir.join("original-backup")).unwrap();
                std::fs::write(&backup, b"old").unwrap();
            },
            |_, _| panic!("с подменённым резервом писать нельзя"),
        )
        .unwrap_err();
        assert!(error.wire().contains("резервное имя изменилось"));
        assert_eq!(std::fs::read(&first).unwrap(), b"old");
        assert_eq!(std::fs::read(&second).unwrap(), b"old");
        assert_eq!(std::fs::read(dir.join("original-backup")).unwrap(), b"old");
        assert_eq!(std::fs::read(error.path().unwrap()).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn in_place_save_writes_the_open_inode_and_reports_a_later_path_substitution() {
        use std::io::Write;
        use std::os::unix::fs::symlink;
        let first = temp_file("linked-after-open.txt", b"old");
        let dir = first.parent().unwrap();
        let second = dir.join("other-link");
        let foreign = dir.join("foreign");
        std::fs::hard_link(&first, &second).unwrap();
        std::fs::write(&foreign, b"foreign").unwrap();
        let error = super::write_in_place_with_hooks(
            &first,
            b"new",
            None,
            || {},
            |file, bytes| {
                std::fs::rename(&first, dir.join("renamed-original"))?;
                symlink(&foreign, &first)?;
                file.write_all(bytes)?;
                file.set_len(bytes.len() as u64)?;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.wire().contains("запись выполнена"));
        assert!(error.wire().contains(&first.display().to_string()));
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&second).unwrap(), b"new");
        assert_eq!(std::fs::read(error.path().unwrap()).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    #[test]
    fn linked_file_save_is_refused_when_verified_descriptor_write_is_unavailable() {
        let first = temp_file("linked-unsupported.txt", b"old");
        let dir = first.parent().unwrap();
        let second = dir.join("other-link");
        std::fs::hard_link(&first, &second).unwrap();
        let error = write_text_file(&first, "new", TextEncoding::Utf8, LineEnding::Lf).unwrap_err();
        assert_eq!(error.code(), "unsupported");
        assert_eq!(std::fs::read(&first).unwrap(), b"old");
        assert_eq!(std::fs::read(&second).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_in_place_write_names_a_separate_backup_of_the_original() {
        use std::io::Write;
        let first = temp_file("linked-backup.txt", b"old contents");
        let dir = first.parent().expect("каталог").to_path_buf();
        let second = dir.join("another-name");
        std::fs::hard_link(&first, &second).expect("жёсткая ссылка");
        let result = write_in_place_with(&first, b"new contents", None, |file, _| {
            file.write_all(b"broken")?;
            Err(std::io::Error::other("ошибка после частичной записи"))
        });
        let error = result.expect_err("запись не удалась");
        let backup = match &error {
            FsError::Io {
                path: Some(path), ..
            } => path,
            _ => panic!("резерв не назван: {error:?}"),
        };
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".tn-backup-")
        );
        assert!(error.wire().contains(&backup.display().to_string()));
        assert_eq!(std::fs::read(backup).expect("резерв"), b"old contents");
        assert_eq!(
            std::fs::read(&first).expect("первое имя"),
            std::fs::read(&second).expect("второе имя")
        );
        assert!(
            crate::ops::leftover_parts(&dir).is_empty(),
            "резерв не часть для уборки"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// На месте — не значит «поверх чужой правки»: сверка содержимого работает и там.
    #[cfg(unix)]
    #[test]
    fn a_hard_linked_file_changed_outside_is_not_overwritten() {
        let first = temp_file("linked-c.txt", b"hello\n");
        let second = first.parent().expect("каталог").join("linked-d.txt");
        std::fs::hard_link(&first, &second).expect("жёсткая ссылка");
        let expected = file_content_hash(&first).expect("свёртка");
        std::fs::write(&first, b"someone else\n").expect("правка снаружи");

        let result = write_text_file_checked(
            &first,
            "mine",
            TextEncoding::Utf8,
            LineEnding::Lf,
            Some(expected),
        );

        assert!(
            matches!(result, Err(FsError::ChangedOnDisk { .. })),
            "чужая правка затёрта: {result:?}"
        );
        assert_eq!(std::fs::read(&first).expect("байты"), b"someone else\n");
    }

    #[test]
    fn failed_metadata_after_publication_reports_both_destination_and_warning() {
        let target = std::path::Path::new("/tmp/published-target");
        let error = FsError::NotFound {
            path: target.to_path_buf(),
        };
        let warnings = vec!["проверьте /tmp/.tn-part-1".to_string()];
        let error = super::after_publication_error(error, target, &warnings);
        assert!(error.wire().contains("публикация выполнена"));
        assert!(error.wire().contains("/tmp/published-target"));
        assert!(error.wire().contains("/tmp/.tn-part-1"));
    }

    #[test]
    fn successful_link_save_as_and_recreate_report_the_retained_name() {
        let context = temp_file("link-context.txt", b"context");
        let dir = context.parent().unwrap();
        let target = dir.join("copy.txt");
        let published = super::write_text_file_new_with(
            &target,
            "edited",
            TextEncoding::Utf8,
            LineEnding::Lf,
            |part, target| {
                std::fs::hard_link(part, target)
                    .map(|()| crate::ops::Publication::Linked(part.to_path_buf()))
                    .map_err(|error| FsError::from_io(&error, target))
            },
        )
        .unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"edited");
        assert_eq!(published.warnings.len(), 1);
        let retained = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".tn-part-")
            })
            .unwrap();
        assert!(published.warnings[0].contains(&retained.display().to_string()));
        assert_eq!(std::fs::read(&retained).unwrap(), b"edited");
        let mixed = dir.join("mixed.txt");
        let mixed_written = super::write_text_file_new_keeping_eols_with(
            &mixed,
            "one\ntwo\n",
            TextEncoding::Utf8,
            &[LineEnding::Crlf, LineEnding::Lf],
            LineEnding::Lf,
            |part, target| {
                std::fs::hard_link(part, target)
                    .map(|()| crate::ops::Publication::Linked(part.to_path_buf()))
                    .map_err(|error| FsError::from_io(&error, target))
            },
        )
        .unwrap();
        assert_eq!(std::fs::read(&mixed).unwrap(), b"one\r\ntwo\n");
        assert_eq!(mixed_written.warnings.len(), 1);
        assert!(mixed_written.warnings[0].contains(".tn-part-"));
        let recreated = dir.join("recreated.txt");
        let published = super::recreate_missing_using(
            &recreated,
            dir,
            b"recovered",
            |_| {},
            |part, target| {
                std::fs::hard_link(part, target)
                    .map(|()| crate::ops::Publication::Linked(part.to_path_buf()))
                    .map_err(|error| FsError::from_io(&error, target))
            },
        )
        .unwrap();
        let super::Published::Linked(name) = published.clone() else {
            panic!("ожидалось оставленное имя")
        };
        assert!(published.warnings()[0].contains(&name.display().to_string()));
        assert_eq!(std::fs::read(&name).unwrap(), b"recovered");
        assert_eq!(std::fs::read(&recreated).unwrap(), b"recovered");
    }

    #[cfg(unix)]
    #[test]
    fn editor_reports_a_temporary_substituted_during_publication() {
        let context = temp_file("publish-race-context", b"context");
        let dir = context.parent().unwrap();
        let target = dir.join("publish-race-target");
        let saved = dir.join("publish-race-saved");
        let error = super::write_bytes_new_using(
            &target,
            b"our text",
            |_| {},
            |part, target| {
                std::fs::rename(part, &saved).unwrap();
                std::fs::write(part, b"foreign").unwrap();
                crate::ops::publish_without_overwrite(part, target)
            },
        )
        .unwrap_err();
        assert!(error.wire().contains("публикация выполнена"));
        assert!(error.wire().contains(&target.display().to_string()));
        assert!(error.temporary_path().is_some());
        assert_eq!(std::fs::read(&target).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"our text");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn editor_replacement_reports_substitution_during_second_rename() {
        let path = temp_file("replace-publication-race", b"original");
        let saved = path.parent().unwrap().join("replace-publication-saved");
        let mut calls = 0;
        let mut backup = None;
        let error = super::write_bytes_atomically_checked_using(
            &path,
            b"edited",
            None,
            |_| {},
            |_, _| {},
            |_, name| backup = Some(name.to_path_buf()),
            |source, target| {
                calls += 1;
                if calls == 2 {
                    std::fs::rename(source, &saved).unwrap();
                    std::fs::write(source, b"foreign").unwrap();
                }
                crate::ops::atomic_rename_no_replace(source, target)
            },
        )
        .unwrap_err();
        assert!(error.wire().contains("публикация выполнена"));
        assert!(
            error
                .wire()
                .contains(&backup.as_ref().unwrap().display().to_string())
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"edited");
        assert_eq!(std::fs::read(backup.unwrap()).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn editor_refuses_a_substituted_temporary_before_publishing_a_new_file() {
        use std::os::unix::fs::symlink;
        let context = temp_file("temp-swap-context", b"context");
        let dir = context.parent().unwrap();
        let target = dir.join("new");
        let foreign = dir.join("foreign");
        let saved = dir.join("saved");
        std::fs::write(&foreign, b"foreign").unwrap();
        let error = super::write_bytes_new_with(&target, b"ours", |part| {
            std::fs::rename(part, &saved).unwrap();
            symlink(&foreign, part).unwrap();
        })
        .unwrap_err();
        assert_eq!(error.code(), "element-changed");
        assert!(!target.exists());
        assert!(
            std::fs::symlink_metadata(error.temporary_path().unwrap())
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&saved).unwrap(), b"ours");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn editor_refuses_a_different_inode_with_identical_contents_in_backup() {
        let path = temp_file("editor-target-identity", b"same bytes");
        let saved = path.with_extension("saved");
        let mut reserved = None;
        let error = super::write_bytes_atomically_checked_hooks(
            &path,
            b"edited",
            None,
            |_| {},
            |target, backup| {
                std::fs::rename(target, &saved).unwrap();
                std::fs::write(target, b"same bytes").unwrap();
                reserved = Some(backup.to_path_buf());
            },
            |_, _| {},
        )
        .unwrap_err();
        let backup = reserved.unwrap();
        assert!(!path.exists());
        assert_eq!(std::fs::read(&saved).unwrap(), b"same bytes");
        assert_eq!(std::fs::read(&backup).unwrap(), b"same bytes");
        assert_eq!(
            std::fs::read(error.temporary_path().unwrap()).unwrap(),
            b"edited"
        );
        assert!(error.wire().contains(&backup.display().to_string()));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn editor_replacement_publishes_and_leaves_no_backup() {
        let path = temp_file("safe-replace.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let published =
            super::write_bytes_atomically_checked(&path, b"edit", Some(expected)).unwrap();
        assert_eq!(
            published,
            super::Published::Renamed,
            "новая версия опубликована, резерва нет"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"edit");
        assert!(published.warnings().is_empty());
        let leftovers: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".tn-"))
            .collect();
        assert!(leftovers.is_empty(), "рядом с файлом пусто: {leftovers:?}");
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn editor_race_before_reserving_keeps_changed_destination_in_named_backup() {
        let path = temp_file("race-before-backup.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let error = super::write_bytes_atomically_checked_hooks(
            &path,
            b"edit",
            Some(expected),
            |_| {},
            |target, _| std::fs::write(target, b"foreign").unwrap(),
            |_, _| {},
        )
        .unwrap_err();
        assert_eq!(
            error.code(),
            "io",
            "не открываем обычный диалог перезаписи без сообщения о резерве"
        );
        let wire = error.wire();
        let backup = path
            .parent()
            .unwrap()
            .read_dir()
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".tn-backup-")
            })
            .unwrap();
        assert!(!path.exists());
        assert_eq!(std::fs::read(&backup).unwrap(), b"foreign");
        assert_eq!(
            std::fs::read(error.temporary_path().unwrap()).unwrap(),
            b"edit"
        );
        assert!(
            wire.contains(&backup.display().to_string())
                && wire.contains(&path.display().to_string())
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn editor_race_after_reserving_never_replaces_a_new_destination() {
        let path = temp_file("race-after-backup.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let mut reserved = None;
        let error = super::write_bytes_atomically_checked_hooks(
            &path,
            b"edit",
            Some(expected),
            |_| {},
            |_, _| {},
            |target, backup| {
                reserved = Some(backup.to_path_buf());
                std::fs::write(target, b"foreign").unwrap();
            },
        )
        .unwrap_err();
        let backup = reserved.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&backup).unwrap(), b"original");
        assert_eq!(
            std::fs::read(error.temporary_path().unwrap()).unwrap(),
            b"edit"
        );
        assert!(error.wire().contains(&backup.display().to_string()));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn editor_refuses_substituted_backup_without_automatic_restore() {
        let path = temp_file("race-backup.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let mut reserved = None;
        let mut saved = None;
        let error = super::write_bytes_atomically_checked_hooks(
            &path,
            b"edit",
            Some(expected),
            |_| {},
            |_, _| {},
            |_, backup| {
                let old = backup.with_extension("saved");
                std::fs::rename(backup, &old).unwrap();
                std::fs::write(backup, b"foreign").unwrap();
                reserved = Some(backup.to_path_buf());
                saved = Some(old);
            },
        )
        .unwrap_err();
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(reserved.as_ref().unwrap()).unwrap(),
            b"foreign"
        );
        assert_eq!(std::fs::read(saved.unwrap()).unwrap(), b"original");
        assert!(
            error
                .wire()
                .contains(&reserved.unwrap().display().to_string())
        );
        assert_eq!(
            std::fs::read(error.temporary_path().unwrap()).unwrap(),
            b"edit"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unavailable_second_rename_leaves_backup_and_temporary_for_manual_recovery() {
        let path = temp_file("second-rename-unavailable.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let mut calls = 0;
        let mut reserved = None;
        let error = super::write_bytes_atomically_checked_using(
            &path,
            b"edit",
            Some(expected),
            |_| {},
            |_, _| {},
            |_, backup| reserved = Some(backup.to_path_buf()),
            |source, target| {
                calls += 1;
                if calls == 1 {
                    crate::ops::atomic_rename_no_replace(source, target)
                } else {
                    None
                }
            },
        )
        .unwrap_err();
        let backup = reserved.unwrap();
        assert!(!path.exists());
        assert_eq!(std::fs::read(&backup).unwrap(), b"original");
        assert_eq!(
            std::fs::read(error.temporary_path().unwrap()).unwrap(),
            b"edit"
        );
        assert!(error.wire().contains(&path.display().to_string()));
        assert!(error.wire().contains(&backup.display().to_string()));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn forced_editor_save_refuses_a_symlink_substituted_for_backup() {
        use std::os::unix::fs::symlink;
        let path = temp_file("forced-backup-link.txt", b"original");
        let foreign = path.parent().unwrap().join("foreign");
        let saved = path.parent().unwrap().join("saved");
        std::fs::write(&foreign, b"foreign").unwrap();
        let mut reserved = None;
        let error = super::write_bytes_atomically_checked_hooks(
            &path,
            b"edit",
            None,
            |_| {},
            |_, _| {},
            |_, backup| {
                std::fs::rename(backup, &saved).unwrap();
                symlink(&foreign, backup).unwrap();
                reserved = Some(backup.to_path_buf());
            },
        )
        .unwrap_err();
        assert!(!path.exists());
        assert_eq!(std::fs::read(&saved).unwrap(), b"original");
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert_eq!(
            std::fs::read_link(reserved.as_ref().unwrap()).unwrap(),
            foreign
        );
        assert!(
            error
                .wire()
                .contains(&reserved.unwrap().display().to_string())
        );
        assert_eq!(
            std::fs::read(error.temporary_path().unwrap()).unwrap(),
            b"edit"
        );
    }

    #[test]
    fn unavailable_noreplace_refuses_editor_save_before_removing_destination() {
        let path = temp_file("simulate-no-noreplace.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let error = super::write_bytes_atomically_checked_using(
            &path,
            b"edit",
            Some(expected),
            |_| {},
            |_, _| {},
            |_, _| panic!("цель не снималась"),
            |_, _| None,
        )
        .unwrap_err();
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(
            std::fs::read(error.temporary_path().unwrap()).unwrap(),
            b"edit"
        );
        assert!(error.wire().contains("не снималось"));
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    #[test]
    fn ordinary_editor_replacement_refuses_without_atomic_noreplace() {
        let path = temp_file("unsupported-save.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let error =
            super::write_bytes_atomically_checked(&path, b"edit", Some(expected)).unwrap_err();
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(
            std::fs::read(error.temporary_path().unwrap()).unwrap(),
            b"edit"
        );
        assert!(error.wire().contains("не снималось"));
    }

    /// Windows умеет `MoveFileExW` без замены, поэтому обычное сохранение идёт через резерв.
    /// Проверяем не только «вернулось Ok»: новая версия на месте, а части и резерва не осталось.
    #[cfg(windows)]
    #[test]
    fn ordinary_editor_replacement_uses_windows_atomic_noreplace() {
        let path = temp_file("atomic-save.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let published = super::write_bytes_atomically_checked(&path, b"edit", Some(expected))
            .expect("Windows умеет перенос без замены");
        assert_eq!(published, Published::Renamed);
        assert_eq!(std::fs::read(&path).unwrap(), b"edit");
        let entries: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(
            entries
                .iter()
                .all(|name| !name.to_string_lossy().starts_with(".tn-")),
            "не осталось ни части, ни резерва: {entries:?}"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn changed_editor_destination_does_not_remove_a_replaced_temporary_name() {
        use std::os::unix::fs::symlink;
        let path = temp_file("changed-temp.txt", b"original");
        let dir = path.parent().unwrap();
        let foreign = dir.join("foreign");
        let saved = dir.join("saved");
        std::fs::write(&foreign, b"foreign").unwrap();
        let expected = file_content_hash(&path).unwrap();
        let result =
            super::write_bytes_atomically_checked_with(&path, b"my edit", Some(expected), |temp| {
                std::fs::rename(temp, &saved).unwrap();
                symlink(&foreign, temp).unwrap();
                std::fs::write(&path, b"changed outside").unwrap();
            });
        let error = result.unwrap_err();
        assert_eq!(error.code(), "changed-on-disk");
        assert_eq!(error.path(), Some(path.as_path()));
        let temp = error.temporary_path().expect("временное имя названо");
        assert_eq!(std::fs::read_link(temp).unwrap(), foreign);
        assert!(error.wire().contains(&temp.display().to_string()));
        assert_eq!(std::fs::read(&saved).unwrap(), b"my edit");
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
        assert_eq!(std::fs::read(&path).unwrap(), b"changed outside");
    }

    #[test]
    fn editor_disappearing_destination_reports_not_found_and_temporary() {
        let path = temp_file("vanished-after-fill.txt", b"original");
        let expected = file_content_hash(&path).unwrap();
        let error =
            super::write_bytes_atomically_checked_with(&path, b"edit", Some(expected), |_| {
                std::fs::remove_file(&path).unwrap();
            })
            .unwrap_err();
        assert_eq!(error.code(), "not-found");
        assert_eq!(error.path(), Some(path.as_path()));
        let temporary = error.temporary_path().expect("временное имя названо");
        assert_eq!(std::fs::read(temporary).unwrap(), b"edit");
        assert!(error.wire().contains(&temporary.display().to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn editor_new_file_failures_preserve_replaced_temporary_names() {
        use std::os::unix::fs::symlink;
        let existing = temp_file("context.txt", b"context");
        let dir = existing.parent().unwrap();
        for recreate in [false, true] {
            let target = dir.join(if recreate { "recreate" } else { "new" });
            let foreign = dir.join(if recreate {
                "foreign-recreate"
            } else {
                "foreign-new"
            });
            let saved = dir.join(if recreate {
                "saved-recreate"
            } else {
                "saved-new"
            });
            std::fs::write(&foreign, b"foreign").unwrap();
            let replace = |temp: &std::path::Path| {
                std::fs::rename(temp, &saved).unwrap();
                symlink(&foreign, temp).unwrap();
                std::fs::write(&target, b"occupied").unwrap();
            };
            let error = if recreate {
                super::recreate_missing_with(&target, dir, b"edit", replace).unwrap_err()
            } else {
                super::write_bytes_new_with(&target, b"edit", replace).unwrap_err()
            };
            assert_eq!(error.code(), "already-exists");
            assert_eq!(error.path(), Some(target.as_path()));
            let temp = error.temporary_path().expect("временное имя названо");
            assert_eq!(std::fs::read_link(temp).unwrap(), foreign);
            assert!(error.wire().contains(&temp.display().to_string()));
            assert_eq!(std::fs::read(&saved).unwrap(), b"edit");
            assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign");
            assert_eq!(std::fs::read(&target).unwrap(), b"occupied");
        }
    }

    /// Аудит 011, A2: файл удалили снаружи, человек ответил «Заменить на диске» — раньше отказ
    /// `not-found`, и текст из буфера терялся. Теперь файл создаётся заново; без подтверждения
    /// (`expected` есть) — по-прежнему отказ: сверка невозможна.
    #[test]
    fn a_file_deleted_outside_is_recreated_only_when_the_person_overwrites() {
        let path = temp_file("gone.txt", b"one\n");
        let expected = file_content_hash(&path).expect("свёртка");
        std::fs::remove_file(&path).expect("удалено снаружи");

        let refused = write_text_file_checked(
            &path,
            "two",
            TextEncoding::Utf8,
            LineEnding::Lf,
            Some(expected),
        );
        assert!(
            matches!(refused, Err(FsError::NotFound { .. })),
            "без подтверждения: {refused:?}"
        );
        assert!(!path.exists(), "файл появился без разрешения");

        let written =
            write_text_file_checked(&path, "two", TextEncoding::Utf8, LineEnding::Lf, None);
        assert!(written.is_ok(), "с подтверждением: {written:?}");
        assert_eq!(std::fs::read(&path).expect("байты"), b"two");
    }

    /// Файл с одиночным `CR`. Раньше чтение сводило его к `LF`, и сохранение без
    /// единой правки меняло байты. Теперь `CR` — такой же конец строки в модели, и круговой рейс
    /// «прочитать → записать без правок» побайтовый.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_cr_only_file_survives_a_round_trip_byte_for_byte() {
        let path = temp_file("cr.txt", b"one\rtwo\rthree\r");
        let file = super::read_text_file(&path, 1 << 20).expect("чтение");
        assert_eq!(
            file.line_ending,
            super::LineEnding::Cr,
            "стиль файла назван"
        );
        assert_eq!(file.text, "one\ntwo\nthree\n", "в буфере всегда `\\n`");
        assert_eq!(file.eols, vec![super::LineEnding::Cr; 3]);
        assert!(!file.mixed, "один стиль — не смесь");

        let written = super::write_text_file_keeping_eols(
            &path,
            &file.text,
            file.encoding,
            &file.eols,
            file.line_ending,
            Some(super::content_hash(&file.bytes)),
        )
        .expect("запись без правок");
        assert_eq!(written.bytes, b"one\rtwo\rthree\r", "те же байты");
        assert_eq!(std::fs::read(&path).expect("байты"), b"one\rtwo\rthree\r");
    }

    /// BOM объявил UTF-8, а байт неверный. `from_utf8_lossy` превратил бы его в
    /// `U+FFFD`, и сохранить файл обратно тем же уже нельзя — поэтому отказ до открытия.
    #[test]
    fn a_utf8_bom_file_with_a_bad_byte_is_refused_instead_of_mangled() {
        let bytes = [0xEF, 0xBB, 0xBF, b'a', 0xFF, b'b'];
        let path = temp_file("bad-utf8.txt", &bytes);
        assert!(matches!(
            super::read_text_file(&path, 1 << 20),
            Err(FsError::NotText { .. })
        ));
        assert_eq!(
            std::fs::read(&path).expect("байты"),
            bytes,
            "файл не тронут"
        );
        // Показ «как байты» (`F3`, forced) потерь не несёт: там текст не пишется.
        assert!(super::read_text_file_forced(&path, 1 << 20, None).is_ok());
    }

    /// Файл удалили снаружи, человек ответил «Заменить на диске». Воссоздание идёт
    /// **без замены**: имя, занятое кем-то за это время, — отказ, чужой файл цел.
    #[test]
    fn recreating_a_deleted_file_never_replaces_one_that_appeared_meanwhile() {
        let dir = std::env::temp_dir().join(format!("tn-recreate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("каталог");
        let target = dir.join("note.txt");
        std::fs::write(&target, b"someone else\n").expect("чужой файл");

        let part = dir.join(".tn-part-note");
        std::fs::write(&part, b"our text").expect("временное имя");
        let result = crate::ops::publish_without_overwrite(&part, &target);

        assert!(
            matches!(result, Err(FsError::AlreadyExists { .. })),
            "занятое имя — отказ: {result:?}"
        );
        assert_eq!(std::fs::read(&target).expect("байты"), b"someone else\n");
        assert_eq!(std::fs::read(&part).expect("часть сохранена"), b"our text");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Висящая ссылка — не «файла нет»: заменить её регулярным файлом значило бы потерять ссылку.
    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_is_not_replaced_by_a_regular_file() {
        let target = temp_file("target.txt", b"one\n");
        let link = target.with_file_name("dangling.txt");
        std::fs::remove_file(&target).expect("цель удалена");
        std::os::unix::fs::symlink("target.txt", &link).expect("ссылка");

        let result =
            write_text_file_checked(&link, "two", TextEncoding::Utf8, LineEnding::Lf, None);

        assert!(
            matches!(result, Err(FsError::NotFound { .. })),
            "{result:?}"
        );
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("ссылка жива")
                .file_type()
                .is_symlink()
        );
    }
}

#[cfg(test)]
mod truncation_tests {
    use super::read_is_truncated;

    /// Файл вырос между `metadata` и чтением. На диске было 64 байта
    /// (предел не превышен), прочитали 65-й — файл стал 9 МиБ. По одному «до» такой буфер выглядел
    /// полным, и «Сохранить как…» делал неполную копию молча.
    #[test]
    fn a_file_that_grew_while_we_read_it_is_called_truncated() {
        assert!(read_is_truncated(65, 64, 9 * 1024 * 1024, 64));
    }

    #[test]
    fn a_file_that_was_already_over_the_limit_is_truncated() {
        assert!(read_is_truncated(65, 700, 700, 64));
    }

    /// Обычный маленький файл усечённым не называется: иначе `F4` открывал бы всё «только для чтения».
    #[test]
    fn a_file_that_fits_is_not_truncated() {
        assert!(read_is_truncated(49, 50, 49, 64));
        assert!(!read_is_truncated(50, 50, 50, 64));
        assert!(!read_is_truncated(64, 64, 64, 64));
    }
}
