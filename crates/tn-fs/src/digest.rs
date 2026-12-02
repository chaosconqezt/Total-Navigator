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
/// большого файла, а не после него. Раньше комментарий обещал именно это, а параметра не было —
/// и файл на сто гигабайт считался до конца при любом «Отменить», держа однозадачную очередь.
pub fn checksums_with(
    path: impl AsRef<Path>,
    control: &dyn crate::ops::Control,
) -> Result<Checksums, FsError> {
    let path = path.as_ref();
    crate::ops::regular_file(path)?;
    let file = std::fs::File::open(path).map_err(|error| FsError::from_io(&error, path))?;
    let mut reader = BufReader::new(file);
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// Одна строка `.sfv`: имя файла и его CRC-32.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SfvEntry {
    pub name: String,
    pub crc32: String,
}

/// Разобрать `.sfv`: `C0FFEE00  file.bin` или `file.bin C0FFEE00`.
pub fn parse_sfv(text: &str) -> Vec<SfvEntry> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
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
            continue;
        };
        if !is_crc(crc32) || name.is_empty() {
            continue;
        }
        entries.push(SfvEntry {
            name: name.trim_start_matches('*').to_string(),
            crc32: crc32.to_ascii_uppercase(),
        });
    }
    entries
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
            Some(problem) => format!("{problem:<4} {}: ждали {}, получили {}", self.name, self.expected,
                self.actual.clone().unwrap_or_else(|| "-".to_string())),
        }
    }
}

/// Проверить файлы по `.sfv` без отмены. Имена ищутся рядом со списком.
pub fn verify_sfv(list: impl AsRef<Path>) -> Result<Vec<VerifyRow>, FsError> {
    verify_sfv_with(list, &crate::ops::CancelToken::new())
}

/// То же с отменой: перед каждым файлом из списка и внутри него — список на тысячу файлов
/// не считается до конца после «Отменить».
pub fn verify_sfv_with(
    list: impl AsRef<Path>,
    control: &dyn crate::ops::Control,
) -> Result<Vec<VerifyRow>, FsError> {
    let list = list.as_ref();
    crate::ops::regular_file(list)?;
    let text = std::fs::read_to_string(list).map_err(|error| FsError::from_io(&error, list))?;
    let base: PathBuf = list.parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut rows = Vec::new();
    for entry in parse_sfv(&text) {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let path = base.join(entry.name.replace('\\', "/"));
        match checksums_with(&path, control) {
            Err(FsError::Canceled) => return Err(FsError::Canceled),
            Ok(actual) => {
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
    Ok(rows)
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
        let rows = verify_sfv(&list).expect("проверка");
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
}
