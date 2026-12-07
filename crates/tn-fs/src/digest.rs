//! Контрольные суммы файлов: CRC-32, MD5 и SHA-256.
//! Пункт меню TC обещает «CRC-суммы (SHA, MD5 и пр.)», поэтому считаем три величины сразу — один
//! проход по файлу, а не три. Список `.sfv` проверяется построчно: имя и CRC-32 разделены пробелом,
//! как в `sfv`-файлах TC.

use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use md5::Md5;
use sha2::{Digest, Sha256};

use crate::error::FsError;

/// Сколько байт читается за раз: файл в гигабайт не должен попасть в память.
const CHUNK: usize = 64 * 1024;
/// SFV обычно содержит одну строку на файл; 16 MiB покрывают сотни тысяч записей, сохраняя
/// конечный объём памяти при случайно переданном чужом/повреждённом документе.
const SFV_LIST_LIMIT: u64 = 16 * 1024 * 1024;

/// Суммы одного файла.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checksums {
    pub size: u64,
    /// CRC-32 (IEEE) восемь hex-цифр в верхнем регистре.
    pub crc32: String,
    pub md5: String,
    pub sha256: String,
}

impl Checksums {
    /// Строка для диалога и протокола: `crc32  md5  sha256  имя (размер)`. Размер — тем же
    /// правилом, что панель и сводка (`tn_core::units::size_text`: `2.9 Мб`, не `3000000 Б`):
    /// одно число — одна подпись на всё приложение.
    pub fn line(&self, name: &str) -> String {
        format!(
            "{}  {}  {}  {name}  ({})",
            self.crc32,
            self.md5,
            self.sha256,
            tn_core::units::size_text(self.size)
        )
    }
}

/// Посчитать суммы файла целиком, без отмены.
pub fn checksums(path: impl AsRef<Path>) -> Result<Checksums, FsError> {
    checksums_with(path, &crate::ops::CancelToken::new())
}

/// Посчитать суммы файла, спрашивая `control` перед каждым куском: отмена приходит посреди
/// большого файла, а не после него, иначе очередь стояла бы до конца счёта.
pub fn checksums_with(
    path: impl AsRef<Path>,
    control: &dyn crate::ops::Control,
) -> Result<Checksums, FsError> {
    let path = path.as_ref();
    let file = crate::ops::open_regular_for_copy(path)?;
    // Размер для прогресса — не украшение: ошибка metadata честно прерывает
    // счёт, а не подставляет знаменатель 0 при живом чтении файла.
    let size = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?
        .len();
    control.start_file(path, size);
    checksums_from_reader(file, path, control)
}

/// Считать именно открытый файл, например временную часть до её публикации.
pub(crate) fn checksums_from_reader(
    reader: impl Read,
    path: &Path,
    control: &dyn crate::ops::Control,
) -> Result<Checksums, FsError> {
    let mut reader = BufReader::new(reader);
    let mut crc = crc32fast::Hasher::new();
    let mut md5 = Md5::new();
    let mut sha = Sha256::new();
    let mut size = 0u64;
    let mut buffer = vec![0u8; CHUNK];
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let read = reader
            .read(&mut buffer)
            .map_err(|error| FsError::from_io(&error, path))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        control.add_bytes(read as u64);
        crc.update(&buffer[..read]);
        md5.update(&buffer[..read]);
        sha.update(&buffer[..read]);
    }
    Ok(Checksums {
        size,
        crc32: format!("{:08X}", crc.finalize()),
        md5: hex(&md5.finalize()),
        sha256: hex(&sha.finalize()),
    })
}

/// Только SHA-256, потоком и с той же отменой. Нужно там, где остальные суммы лишние:
/// поиск одинаковых файлов сравнивает содержимое, а CRC-32 и MD5 ему не нужны —
/// а MD5 в этой связке самый медленный из трёх.
pub fn sha256_with(
    path: impl AsRef<Path>,
    control: &dyn crate::ops::Control,
) -> Result<String, FsError> {
    let path = path.as_ref();
    let file = crate::ops::open_regular_for_copy(path)?;
    // Размер для прогресса — не украшение: ошибка metadata честно прерывает
    // счёт, а не подставляет знаменатель 0 при живом чтении файла.
    let size = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?
        .len();
    control.start_file(path, size);
    let mut reader = BufReader::new(file);
    let mut sha = Sha256::new();
    let mut buffer = vec![0u8; CHUNK];
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let read = reader
            .read(&mut buffer)
            .map_err(|error| FsError::from_io(&error, path))?;
        if read == 0 {
            break;
        }
        control.add_bytes(read as u64);
        sha.update(&buffer[..read]);
    }
    Ok(hex(&sha.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// Одна строка `.sfv`: имя файла и его CRC-32.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SfvEntry {
    pub name: String,
    pub crc32: String,
}

/// Строка `.sfv`, которую не удалось прочитать. Молча пропустить её значило бы назвать проверку
/// полной, когда часть списка не проверена.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SfvSkip {
    /// Номер строки с единицы — человеку нужно найти её в файле.
    pub line: usize,
    pub text: String,
}

/// Разобранный список: что поняли и что не поняли.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SfvList {
    pub entries: Vec<SfvEntry>,
    pub skipped: Vec<SfvSkip>,
}

/// Разобрать `.sfv`: `C0FFEE00  file.bin` или `file.bin C0FFEE00`.
/// Только элементы: строки, которые не разобрались, видны в `parse_sfv_detailed`.
pub fn parse_sfv(text: &str) -> Vec<SfvEntry> {
    parse_sfv_detailed(text).entries
}

/// То же, но с названными неразобранными строками. Пустая строка и комментарий (`;…`) — не
/// «не разобрано»: это законный пропуск, и жаловаться на него нечего.
pub fn parse_sfv_detailed(text: &str) -> SfvList {
    let mut list = SfvList::default();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let first = parts.next().unwrap_or_default().trim();
        let rest = parts.next().unwrap_or_default().trim();
        let is_crc = |text: &str| text.len() == 8 && text.chars().all(|c| c.is_ascii_hexdigit());
        let (crc32, name) = if is_crc(first) {
            (first, rest)
        } else if let Some((name, last)) = line.rsplit_once(char::is_whitespace) {
            (last, name.trim_end())
        } else {
            list.skipped.push(SfvSkip {
                line: index + 1,
                text: line.to_string(),
            });
            continue;
        };
        if !is_crc(crc32) || name.is_empty() {
            list.skipped.push(SfvSkip {
                line: index + 1,
                text: line.to_string(),
            });
            continue;
        }
        list.entries.push(SfvEntry {
            name: name.trim_start_matches('*').to_string(),
            crc32: crc32.to_ascii_uppercase(),
        });
    }
    list
}

/// Итог проверки одного файла из `.sfv`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyRow {
    pub name: String,
    pub expected: String,
    pub actual: Option<String>,
    /// Пусто — совпало; иначе причина.
    pub problem: Option<&'static str>,
}

impl VerifyRow {
    pub fn ok(&self) -> bool {
        self.problem.is_none()
    }

    /// Строка отчёта: `ok  имя`, `bad  имя: ждали …` и т. д.
    pub fn line(&self) -> String {
        match self.problem {
            None => format!("ok   {}", self.name),
            Some(problem) => format!(
                "{problem:<4} {}: ждали {}, получили {}",
                self.name,
                self.expected,
                self.actual.clone().unwrap_or_else(|| "-".to_string())
            ),
        }
    }
}

/// Итог проверки списка: строки по файлам и строки, которые не разобрались.
///
/// `skipped` не пусто — значит проверка **неполная**, и об этом обязан сказать отчёт, а не человек,
/// заметивший это сам.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyReport {
    pub rows: Vec<VerifyRow>,
    pub skipped: Vec<SfvSkip>,
}

impl VerifyReport {
    /// Список прочитан целиком: ни одной неразобранной строки.
    pub fn complete(&self) -> bool {
        self.skipped.is_empty()
    }

    /// Строка о неразобранном — одна, для отчёта. `None` — разобрано всё.
    pub fn skipped_note(&self) -> Option<String> {
        if self.skipped.is_empty() {
            return None;
        }
        let first = &self.skipped[0];
        Some(format!(
            "строки не разобраны: {} (первая — строка {}: «{}»)",
            self.skipped.len(),
            first.line,
            first.text
        ))
    }
}

/// Проверить файлы по `.sfv` без отмены. Имена ищутся рядом со списком.
pub fn verify_sfv(list: impl AsRef<Path>) -> Result<VerifyReport, FsError> {
    verify_sfv_with(list, &crate::ops::CancelToken::new())
}

/// То же с отменой: перед каждым файлом из списка и внутри него — список на тысячу файлов
/// не считается до конца после «Отменить».
pub fn verify_sfv_with(
    list: impl AsRef<Path>,
    control: &dyn crate::ops::Control,
) -> Result<VerifyReport, FsError> {
    let list = list.as_ref();
    let text = crate::ops::read_regular_text_bounded(list, SFV_LIST_LIMIT)?;
    let base: PathBuf = list
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let canonical_base =
        std::fs::canonicalize(&base).map_err(|error| FsError::from_io(&error, &base))?;
    let parsed = parse_sfv_detailed(&text);
    let mut rows = Vec::new();
    for entry in parsed.entries {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let Some(relative) = sfv_relative_path(&entry.name) else {
            rows.push(VerifyRow {
                name: entry.name,
                expected: entry.crc32,
                actual: None,
                problem: Some("путь"),
            });
            continue;
        };
        let path = canonical_base.join(relative);
        let resolved = match std::fs::canonicalize(&path) {
            Ok(resolved) if resolved.starts_with(&canonical_base) => resolved,
            Ok(_) => {
                rows.push(VerifyRow {
                    name: entry.name,
                    expected: entry.crc32,
                    actual: None,
                    problem: Some("путь"),
                });
                continue;
            }
            Err(_) => {
                rows.push(VerifyRow {
                    name: entry.name,
                    expected: entry.crc32,
                    actual: None,
                    problem: Some("нет"),
                });
                continue;
            }
        };
        match checksums_sfv_file(&resolved, control) {
            Err(FsError::Canceled) => return Err(FsError::Canceled),
            Ok(actual) => {
                control.add_file();
                let problem = (actual.crc32 != entry.crc32).then_some("bad");
                rows.push(VerifyRow {
                    name: entry.name,
                    expected: entry.crc32,
                    actual: Some(actual.crc32),
                    problem,
                });
            }
            Err(_) => rows.push(VerifyRow {
                name: entry.name,
                expected: entry.crc32,
                actual: None,
                problem: Some("нет"),
            }),
        }
    }
    Ok(VerifyReport {
        rows,
        skipped: parsed.skipped,
    })
}

#[cfg(target_os = "linux")]
fn checksums_sfv_file(
    path: &Path,
    control: &dyn crate::ops::Control,
) -> Result<Checksums, FsError> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| FsError::from_io(&error, path))?;
    if !metadata.file_type().is_file() {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    let shot = crate::ops::snapshot_from_metadata(path, &metadata);
    let file = crate::ops::open_regular_snapshot_read(&shot)?;
    let result = checksums_from_reader(&file, path, control)?;
    let after = file
        .metadata()
        .map_err(|error| FsError::from_io(&error, path))?;
    if !shot.same_element(&crate::ops::snapshot_from_metadata(path, &after)) || !shot.still_same() {
        return Err(FsError::ElementChanged {
            path: path.to_path_buf(),
        });
    }
    Ok(result)
}

#[cfg(not(target_os = "linux"))]
fn checksums_sfv_file(
    path: &Path,
    control: &dyn crate::ops::Control,
) -> Result<Checksums, FsError> {
    checksums_with(path, control)
}

/// В списке разрешены только относительные имена внутри его каталога. Правила применяются
/// одинаково к разделителям Windows и Unix, даже если список создан на другой ОС.
fn sfv_relative_path(name: &str) -> Option<PathBuf> {
    use std::path::Component;
    let normalized = name.replace('\\', "/");
    if normalized.is_empty() || normalized.starts_with('/') || normalized.contains(':') {
        return None;
    }
    let path = Path::new(&normalized);
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    if !path
        .components()
        .any(|component| matches!(component, Component::Normal(_)))
    {
        return None;
    }
    Some(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("tn-digest-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог");
        path
    }

    #[test]
    fn sfv_list_accepts_exact_limit_and_refuses_limit_plus_one() {
        let root = dir("sfv-limit");
        let list = root.join("large.sfv");
        std::fs::write(&list, vec![b';'; SFV_LIST_LIMIT as usize]).expect("точный предел");
        let report = verify_sfv(&list).expect("ровно лимит разбирается");
        assert!(report.rows.is_empty());
        assert!(report.skipped.is_empty());

        std::fs::write(&list, vec![b';'; SFV_LIST_LIMIT as usize + 1]).expect("предел плюс один");
        let error = verify_sfv(&list).expect_err("сверх лимита — отказ до разбора");
        assert!(error.to_string().contains("предел чтения"), "{error}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sfv_rejects_absolute_and_parent_paths_without_reading_them() {
        let root = dir("sfv-outside");
        let inside = root.join("inside");
        std::fs::create_dir(&inside).unwrap();
        let foreign = root.join("foreign.txt");
        std::fs::write(&foreign, b"123456789").unwrap();
        let list = inside.join("list.sfv");
        std::fs::write(
            &list,
            format!(
                "../foreign.txt CBF43926\n{} CBF43926\nC:\\foreign.txt CBF43926\n",
                foreign.display()
            ),
        )
        .unwrap();
        let report = verify_sfv(&list).unwrap();
        assert_eq!(report.rows.len(), 3);
        assert!(
            report
                .rows
                .iter()
                .all(|row| row.problem == Some("путь") && row.actual.is_none())
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn sfv_rejects_symlink_that_resolves_outside_its_directory() {
        use std::os::unix::fs::symlink;
        let root = dir("sfv-symlink-outside");
        let inside = root.join("inside");
        std::fs::create_dir(&inside).unwrap();
        let foreign = root.join("foreign.txt");
        std::fs::write(&foreign, b"123456789").unwrap();
        symlink(&foreign, inside.join("link.txt")).unwrap();
        let list = inside.join("list.sfv");
        std::fs::write(&list, "link.txt CBF43926\n").unwrap();
        let report = verify_sfv(&list).unwrap();
        assert_eq!(report.rows[0].problem, Some("путь"));
        assert_eq!(report.rows[0].actual, None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn crc32_matches_the_known_vector() {
        // CRC-32(IEEE) от "123456789" — 0xCBF43926, это проверочное значение стандарта.
        let path = dir("crc").join("check.txt");
        std::fs::write(&path, b"123456789").expect("файл");
        let sums = checksums(&path).expect("суммы");
        assert_eq!(sums.crc32, "CBF43926");
        assert_eq!(sums.size, 9);
        // MD5 и SHA-256 того же входа — тоже проверочные значения.
        assert_eq!(sums.md5, "25F9E794323B453885F5181F1B624D0B");
        assert_eq!(
            sums.sha256,
            "15E2B0D3C33891EBB0F1EF609EC419420C20E320CE94C65FBC8C3312448EB225"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_empty_file_has_the_empty_hashes() {
        let path = dir("empty").join("empty.bin");
        std::fs::write(&path, b"").expect("файл");
        let sums = checksums(&path).expect("суммы");
        assert_eq!(sums.crc32, "00000000");
        assert_eq!(sums.md5, "D41D8CD98F00B204E9800998ECF8427E");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn sfv_lists_are_read_in_both_orders_and_comments_skipped() {
        let text = "; комментарий\nCBF43926  check.txt\nother.bin  D41D8CD9\n\n";
        let entries = parse_sfv(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "check.txt");
        assert_eq!(entries[0].crc32, "CBF43926");
        assert_eq!(entries[1].name, "other.bin", "файл первым — тоже бывает");
        assert_eq!(entries[1].crc32, "D41D8CD9");
    }

    #[test]
    fn verification_reports_ok_bad_and_missing() {
        let dir = dir("verify");
        std::fs::write(dir.join("good.txt"), b"123456789").expect("файл");
        std::fs::write(dir.join("bad.txt"), b"other").expect("файл");
        let list = dir.join("list.sfv");
        std::fs::write(
            &list,
            "CBF43926  good.txt\nCBF43926  bad.txt\nCBF43926  gone.txt\n",
        )
        .expect("список");
        let report = verify_sfv(&list).expect("проверка");
        assert!(report.complete(), "все строки разобраны");
        let rows = &report.rows;
        assert_eq!(rows.len(), 3);
        assert!(rows[0].ok(), "{}", rows[0].line());
        assert_eq!(rows[1].problem, Some("bad"));
        assert_eq!(rows[2].problem, Some("нет"));
        assert!(rows[1].line().contains("CBF43926"), "{}", rows[1].line());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Размер в строке сумм назван так же, как в панели (`2.9 Мб`), а не сырыми байтами:
    /// одно число — одна подпись (`units.rs`).
    #[test]
    fn the_size_in_a_checksum_line_is_named_the_way_the_pane_names_it() {
        let sums = Checksums {
            size: 3_000_000,
            crc32: "CBF43926".to_string(),
            md5: "MD5".to_string(),
            sha256: "SHA".to_string(),
        };
        let line = sums.line("data.bin");
        assert!(line.ends_with("(2.9 Мб)"), "{line}");
        assert!(!line.contains("3000000"), "{line}");
    }

    /// Отмена спрашивается между кусками: файл в несколько кусков, «Отменить» после первого —
    /// и сумма не считается, а не доходит до конца. Раньше отмена была только между файлами.
    #[test]
    fn checksums_report_the_file_size_and_every_byte_read() {
        use std::sync::atomic::{AtomicU64, Ordering};

        struct Counting {
            bytes: AtomicU64,
            started: AtomicU64,
        }
        impl crate::ops::Control for Counting {
            fn is_cancelled(&self) -> bool {
                false
            }
            fn add_bytes(&self, bytes: u64) {
                self.bytes.fetch_add(bytes, Ordering::SeqCst);
            }
            fn start_file(&self, _path: &std::path::Path, size: u64) {
                self.started.store(size, Ordering::SeqCst);
            }
        }

        let dir = dir("report");
        let path = dir.join("data.bin");
        std::fs::write(&path, vec![3u8; 12345]).expect("файл");
        let control = Counting {
            bytes: AtomicU64::new(0),
            started: AtomicU64::new(0),
        };
        let sums = checksums_with(&path, &control).expect("суммы");
        assert_eq!(sums.size, 12345);
        assert_eq!(
            control.started.load(Ordering::SeqCst),
            12345,
            "размер файла назван в начале"
        );
        assert_eq!(
            control.bytes.load(Ordering::SeqCst),
            12345,
            "каждый прочитанный байт доложен"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancellation_is_heard_between_chunks_not_after_the_whole_file() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        /// «Пульт», который отменяет после `after`-го вопроса.
        struct StopAfter(AtomicUsize);
        impl crate::ops::Control for StopAfter {
            fn is_cancelled(&self) -> bool {
                self.0.fetch_add(1, Ordering::SeqCst) >= 1
            }
        }

        let dir = dir("cancel");
        let path = dir.join("big.bin");
        std::fs::write(&path, vec![7u8; 5 * CHUNK]).expect("файл в пять кусков");
        let whole = checksums(&path).expect("без отмены");
        assert_eq!(whole.size, 5 * CHUNK as u64);

        let control = StopAfter(AtomicUsize::new(0));
        let result = checksums_with(&path, &control);

        assert!(matches!(result, Err(FsError::Canceled)), "{result:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// строка, которую не разобрали, называется, а не выбрасывается молча.
    #[test]
    fn a_line_that_cannot_be_read_is_named_instead_of_dropped() {
        let text = "; комментарий — не строка данных\n\nCBF43926 file.bin\nмусор без суммы\n";
        let parsed = parse_sfv_detailed(text);
        assert_eq!(parsed.entries.len(), 1, "одна строка разобрана: {parsed:?}");
        assert_eq!(parsed.skipped.len(), 1, "одна не разобрана: {parsed:?}");
        assert_eq!(parsed.skipped[0].line, 4, "номер строки с единицы");
        assert_eq!(parsed.skipped[0].text, "мусор без суммы");
    }

    /// Список с мусорной строкой даёт отчёт, который говорит «неполная проверка».
    #[test]
    fn a_list_with_a_bad_line_says_the_check_is_incomplete() {
        let dir = dir("sfv-skip");
        std::fs::write(dir.join("file.bin"), b"data").expect("файл");
        let crc = checksums(&dir.join("file.bin")).expect("сумма").crc32;
        let list = dir.join("list.sfv");
        std::fs::write(&list, format!("{crc} file.bin\nэто не строка списка\n")).expect("список");

        let report = verify_sfv(&list).expect("проверка");
        assert_eq!(report.rows.len(), 1, "хорошая строка проверена");
        assert!(report.rows[0].ok(), "сумма совпала");
        assert!(!report.complete(), "проверка неполная");
        let note = report.skipped_note().expect("строка о пропуске");
        assert!(note.contains("строки не разобраны: 1"), "{note}");
        assert!(note.contains("строка 2"), "{note}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
