//! Сравнение двух файлов по содержимому — пункт TC «Сравнить по содержимому…».
//! Файлы читаются двумя потоками по 64 КиБ: сравнение не поднимает гигабайты в память и не
//! врёт про «одинаковые» по одному размеру.

use std::path::Path;

use crate::error::FsError;

const CHUNK: usize = 64 * 1024;

/// Итог сравнения.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareReport {
    /// `true`, если файлы совпали байт в байт.
    pub same: bool,
    /// Сколько байт совпало до первого расхождения.
    pub same_bytes: u64,
    /// Первый отличающийся байт (с нуля).
    pub difference: Option<u64>,
    pub left_size: u64,
    pub right_size: u64,
}

impl CompareReport {
    /// Строка для окна отчёта.
    pub fn line(&self, left: &str, right: &str) -> String {
        if self.same {
            return format!(
                "одинаковые: {left} и {right} — {} Б, ни одного расхождения",
                self.left_size
            );
        }
        let at = self.difference.unwrap_or(self.same_bytes);
        format!(
            "разные: {left} и {right}\nпервое расхождение в байте {at} (с нуля)\n\
             совпало {} Б, размеры {} и {} Б",
            self.same_bytes, self.left_size, self.right_size
        )
    }
}

/// Дочитать буфер до конца или до конца файла.
/// `read` вправе вернуть меньше, чем просили: канал отдаёт кусками, сеть и FUSE — как получится.
/// Сравнивать «сколько прочиталось у каждого» нельзя: короткое чтение читалось как «файл
/// кончился», и два одинаковых файла объявлялись разными на байте 4096. Дочитываем — тогда
/// меньше полного буфера значит ровно одно: конец файла.
fn fill<R: std::io::Read>(file: &mut R, buffer: &mut [u8], path: &Path) -> Result<usize, FsError> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(FsError::from_io(&error, path)),
        }
    }
    Ok(filled)
}

/// Сравнить два файла.
pub fn compare_files(left: &Path, right: &Path) -> Result<CompareReport, FsError> {
    compare_files_with(left, right, &crate::ops::CancelToken::new())
}

/// То же с отменой: спрашивается перед каждым куском, поэтому гигабайты сравниваются
/// в рабочем потоке и останавливаются по «Отменить», а не по окончании файлов.
pub fn compare_files_with(
    left: &Path,
    right: &Path,
    control: &dyn crate::ops::Control,
) -> Result<CompareReport, FsError> {
    // На Linux проверяем и удерживаем именно открытые обычные файлы: подмена на FIFO
    // между проверкой пути и открытием не должна блокировать поток сравнения.
    let mut a = crate::ops::open_regular_for_copy(left)?;
    let mut b = crate::ops::open_regular_for_copy(right)?;
    let left_size = a
        .metadata()
        .map_err(|error| FsError::from_io(&error, left))?
        .len();
    let right_size = b
        .metadata()
        .map_err(|error| FsError::from_io(&error, right))?
        .len();
    // Пара файлов — один «текущий файл» для прогресса: сумма размеров обеих сторон.
    control.start_file(left, left_size + right_size);
    let mut buffer_a = vec![0u8; CHUNK];
    let mut buffer_b = vec![0u8; CHUNK];
    let mut offset = 0u64;
    loop {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        let read_a = fill(&mut a, &mut buffer_a, left)?;
        let read_b = fill(&mut b, &mut buffer_b, right)?;
        let common = read_a.min(read_b);
        if let Some(index) = (0..common).position(|index| buffer_a[index] != buffer_b[index]) {
            return Ok(CompareReport {
                same: false,
                same_bytes: offset + index as u64,
                difference: Some(offset + index as u64),
                left_size,
                right_size,
            });
        }
        if read_a != read_b {
            // Один файл кончился раньше: расхождение — на первом лишнем байте.
            return Ok(CompareReport {
                same: false,
                same_bytes: offset + common as u64,
                difference: Some(offset + common as u64),
                left_size,
                right_size,
            });
        }
        if read_a == 0 {
            break;
        }
        control.add_bytes((read_a + read_b) as u64);
        offset += read_a as u64;
    }
    Ok(CompareReport {
        same: true,
        same_bytes: offset,
        difference: None,
        left_size,
        right_size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("tn-compare-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("каталог");
        path
    }

    #[test]
    fn identical_files_report_no_difference() {
        let dir = dir("same");
        let left = dir.join("a.bin");
        let right = dir.join("b.bin");
        std::fs::write(&left, vec![7u8; 200_000]).expect("файл");
        std::fs::write(&right, vec![7u8; 200_000]).expect("файл");
        let report = compare_files(&left, &right).expect("сравнение");
        assert!(report.same);
        assert_eq!(report.difference, None);
        assert_eq!(report.left_size, 200_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_tree_deeper_than_the_compare_limit_is_an_error_not_a_stack_overflow() {
        let dir = dir("deep");
        let left = dir.join("left");
        let right = dir.join("right");
        let (mut l, mut r) = (left.clone(), right.clone());
        std::fs::create_dir_all(&l).unwrap();
        std::fs::create_dir_all(&r).unwrap();
        for _ in 0..MAX_COMPARE_DEPTH + 8 {
            l.push("a");
            r.push("a");
            std::fs::create_dir(&l).unwrap();
            std::fs::create_dir(&r).unwrap();
        }

        let result = compare_dirs(&left, &right, true, false);
        assert!(
            matches!(result, Err(FsError::Io { .. })),
            "глубже предела — честный отказ, не переполнение стека"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_different_byte_is_named() {
        let dir = dir("diff");
        let left = dir.join("a.bin");
        let right = dir.join("b.bin");
        let mut bytes = vec![1u8; 1000];
        std::fs::write(&left, &bytes).expect("файл");
        bytes[500] = 2;
        std::fs::write(&right, &bytes).expect("файл");
        let report = compare_files(&left, &right).expect("сравнение");
        assert!(!report.same);
        assert_eq!(report.difference, Some(500));
        assert_eq!(report.same_bytes, 500);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Источник отдаёт данные кусками: `read` возвращает меньше запрошенного. Одинаковые байты не
    /// должны превращаться в «разные» только потому, что один источник отдаёт по 100 байт, а другой —
    /// по 64 КиБ. Раньше вторым источником был настоящий FIFO; теперь канал под именем — отказ
    /// (см. следующий тест), поэтому куски отдаёт читатель в памяти — проверяется та же `fill`.
    #[test]
    fn a_stream_that_answers_in_pieces_is_not_a_difference() {
        /// Отдаёт данные двумя кусками: сначала `first` байт, потом всё остальное.
        struct Dribble<'a> {
            data: &'a [u8],
            given: usize,
            first: usize,
        }
        impl std::io::Read for Dribble<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if self.given == self.data.len() {
                    return Ok(0);
                }
                let take = if self.given == 0 {
                    self.first
                } else {
                    buffer.len()
                }
                .min(self.data.len() - self.given);
                buffer[..take].copy_from_slice(&self.data[self.given..self.given + take]);
                self.given += take;
                Ok(take)
            }
        }
        let data: Vec<u8> = (0..200_000u32).map(|index| (index % 251) as u8).collect();
        let mut left = Dribble {
            data: &data,
            given: 0,
            first: 100,
        };
        let mut right = Dribble {
            data: &data,
            given: 0,
            first: 65_536,
        };
        let mut buffer_a = vec![0u8; CHUNK];
        let mut buffer_b = vec![0u8; CHUNK];
        let mut compared = 0usize;
        loop {
            let read_a = fill(&mut left, &mut buffer_a, Path::new("left")).expect("чтение");
            let read_b = fill(&mut right, &mut buffer_b, Path::new("right")).expect("чтение");
            // Короткое чтение — не конец файла: оба дочитаны до одного размера.
            assert_eq!(
                read_a, read_b,
                "кусочки разной длины объявлены разным размером"
            );
            if read_a == 0 {
                break;
            }
            assert_eq!(
                &buffer_a[..read_a],
                &buffer_b[..read_b],
                "одинаковые байты — не расхождение"
            );
            compared += read_a;
        }
        assert_eq!(compared, data.len(), "прочитано всё");
    }

    /// Канал под именем — отказ **до** `open`: сравнение идёт в потоке окна, а `open` на FIFO
    /// без писателя блокируется навсегда, и отменить его нечем.
    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_before_it_can_block_the_caller() {
        let dir = dir("fifo");
        let file = dir.join("a.bin");
        let pipe = dir.join("b.fifo");
        std::fs::write(&file, b"payload").expect("файл");
        let path = std::ffi::CString::new(pipe.to_str().expect("путь")).expect("cstring");
        // `libc` — зависимость не этого крейта: объявление своё, как в `time.rs`.
        unsafe extern "C" {
            fn mkfifo(pathname: *const std::ffi::c_char, mode: u32) -> std::ffi::c_int;
        }
        assert_eq!(unsafe { mkfifo(path.as_ptr(), 0o600) }, 0, "канал создан");

        let refused = compare_files(&file, &pipe);

        assert!(
            matches!(refused, Err(FsError::SpecialFile { .. })),
            "канал открыт вместо отказа: {refused:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_shorter_file_differs_at_its_end_not_by_size_alone() {
        let dir = dir("short");
        let left = dir.join("a.bin");
        let right = dir.join("b.bin");
        std::fs::write(&left, b"prefix").expect("файл");
        std::fs::write(&right, b"prefix-and-more").expect("файл");
        let report = compare_files(&left, &right).expect("сравнение");
        assert!(!report.same);
        assert_eq!(report.difference, Some(6));
        assert_eq!(report.left_size, 6);
        assert_eq!(report.right_size, 15);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Строка отчёта о сравнении каталогов.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirDiffRow {
    /// Путь относительно сравниваемых каталогов.
    pub name: String,
    /// `same` | `differs` | `left` | `right` | `type`.
    pub state: &'static str,
    pub note: String,
}

impl DirDiffRow {
    pub fn line(&self) -> String {
        match self.state {
            "same" => format!("ok     {}", self.name),
            "differs" => format!("≠      {}: {}", self.name, self.note),
            "left" => format!("←      {}: {}", self.name, self.note),
            "right" => format!("→      {}: {}", self.name, self.note),
            _ => format!("тип    {}: {}", self.name, self.note),
        }
    }

    pub fn same(&self) -> bool {
        self.state == "same"
    }
}

/// Сравнить два каталога по именам и содержимому файлов. `recursive` — заходить во вложенные
/// каталоги; `hide_same` — не показывать совпавшие строки (в отчёте останутся расхождения).
pub fn compare_dirs(
    left: &Path,
    right: &Path,
    recursive: bool,
    hide_same: bool,
) -> Result<Vec<DirDiffRow>, FsError> {
    compare_dirs_with(
        left,
        right,
        recursive,
        hide_same,
        &crate::ops::CancelToken::new(),
    )
}

/// То же с отменой и репортом: имена сопоставляются по ходу, каждый файл — в счётчик.
pub fn compare_dirs_with(
    left: &Path,
    right: &Path,
    recursive: bool,
    hide_same: bool,
    control: &dyn crate::ops::Control,
) -> Result<Vec<DirDiffRow>, FsError> {
    let mut rows = Vec::new();
    // Рекурсия по глубине до MAX_COMPARE_DEPTH в дебаге не влезает в обычный
    // стек потока (2 МиБ у воркера и тестовых потоков): кадр уровня крупный.
    // Поэтому обход идёт в потоке со стеком с запасом — предел глубины при
    // этом остаётся честным отказом, а не переполнением стека вызывающего.
    let result = std::thread::scope(|scope| {
        let spawned = std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, || {
                compare_level(
                    left,
                    right,
                    Path::new(""),
                    recursive,
                    hide_same,
                    &mut rows,
                    control,
                    0,
                )
            });
        match spawned {
            Ok(handle) => match handle.join() {
                Ok(result) => result,
                Err(payload) => std::panic::resume_unwind(payload),
            },
            Err(error) => Err(FsError::Io {
                path: Some(left.to_path_buf()),
                message: format!("поток сравнения не запустился: {error}"),
            }),
        }
    });
    result?;
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}

/// Запись каталога: имя как есть и признак каталога. Имя хранится `OsString`, а не строкой:
/// два разных не-UTF-8 имени не должны сливаться в один ключ.
struct Named {
    name: std::ffi::OsString,
    is_dir: bool,
}

/// Ключ карты — **байты** имени (`names::name_key`), значение — сама запись. Строка для экрана
/// строится отдельно (`names::shown_name`), уже после того, как нужная запись найдена.
fn read_names(path: &Path) -> Result<std::collections::BTreeMap<Vec<u8>, Named>, FsError> {
    let mut map = std::collections::BTreeMap::new();
    let dir = std::fs::read_dir(path).map_err(|error| FsError::from_io(&error, path))?;
    for entry in dir {
        let entry = entry.map_err(|error| FsError::from_io(&error, path))?;
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        let name = entry.file_name();
        map.insert(crate::names::name_key(&name), Named { name, is_dir });
    }
    Ok(map)
}

/// Предел глубины рекурсивного сравнения каталогов: тот же смысл, что
/// `MAX_WALK_DEPTH` в `ops` (стек процесса дороже правды), но свой предел —
/// у сравнения свой кадр и свой контракт отказа.
const MAX_COMPARE_DEPTH: usize = 512;

fn compare_level(
    left: &Path,
    right: &Path,
    prefix: &Path,
    recursive: bool,
    hide_same: bool,
    rows: &mut Vec<DirDiffRow>,
    control: &dyn crate::ops::Control,
    depth: usize,
) -> Result<(), FsError> {
    if depth > MAX_COMPARE_DEPTH {
        return Err(FsError::Io {
            path: Some(left.to_path_buf()),
            message: format!(
                "каталог глубже предела сравнения {MAX_COMPARE_DEPTH} уровней: сравнение остановлено"
            ),
        });
    }
    let left_names = read_names(left)?;
    let right_names = read_names(right)?;
    let mut keys: Vec<&Vec<u8>> = left_names.keys().chain(right_names.keys()).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        if control.is_cancelled() {
            return Err(FsError::Canceled);
        }
        // Имя берём у той стороны, где запись есть: путь строится от `OsString`, а не от
        // строки с заменителем.
        let Some(named) = left_names.get(key).or_else(|| right_names.get(key)) else {
            return Err(FsError::Io {
                path: Some(prefix.to_path_buf()),
                message: "не удалось сопоставить имя при сравнении каталогов".to_string(),
            });
        };
        let name = named.name.clone();
        let relative = prefix.join(&name);
        let shown = relative.to_string_lossy().into_owned();
        let left_is_dir = left_names.get(key).map(|named| named.is_dir);
        let right_is_dir = right_names.get(key).map(|named| named.is_dir);
        match (left_is_dir, right_is_dir) {
            (Some(left_dir), Some(right_dir)) if left_dir != right_dir => rows.push(DirDiffRow {
                name: shown,
                state: "type",
                note: "слева каталог, справа файл (или наоборот)".to_string(),
            }),
            (Some(_), Some(_)) => {
                let left_path = left.join(&name);
                let right_path = right.join(&name);
                if left_is_dir == Some(true) {
                    if recursive {
                        // Ряды пишутся сразу в общий вектор: промежуточный
                        // `nested` ничего не преобразовывал, а только копировал.
                        compare_level(
                            &left_path,
                            &right_path,
                            &relative,
                            recursive,
                            hide_same,
                            rows,
                            control,
                            depth + 1,
                        )?;
                    }
                    continue;
                }
                let report = compare_files_with(&left_path, &right_path, control)?;
                control.add_file();
                if report.same {
                    if !hide_same {
                        rows.push(DirDiffRow {
                            name: shown,
                            state: "same",
                            note: format!("{} Б", report.left_size),
                        });
                    }
                } else {
                    let at = report.difference.unwrap_or(report.same_bytes);
                    rows.push(DirDiffRow {
                        name: shown,
                        state: "differs",
                        note: format!(
                            "байт {at}, размеры {} и {} Б",
                            report.left_size, report.right_size
                        ),
                    });
                }
            }
            (Some(_), None) => rows.push(DirDiffRow {
                name: shown,
                state: "left",
                note: "только слева".to_string(),
            }),
            (None, Some(_)) => rows.push(DirDiffRow {
                name: shown,
                state: "right",
                note: "только справа".to_string(),
            }),
            (None, None) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod dir_tests {
    use super::*;

    fn dirs(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("tn-cmpdirs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let left = base.join("left");
        let right = base.join("right");
        std::fs::create_dir_all(left.join("sub")).expect("каталог");
        std::fs::create_dir_all(right.join("sub")).expect("каталог");
        (left, right)
    }

    #[test]
    fn equal_folders_say_ok_and_only_left_right_are_named() {
        let (left, right) = dirs("flat");
        std::fs::write(left.join("same.txt"), b"abc").expect("файл");
        std::fs::write(right.join("same.txt"), b"abc").expect("файл");
        std::fs::write(left.join("only-left.txt"), b"x").expect("файл");
        let rows = compare_dirs(&left, &right, false, false).expect("сравнение");
        let states: Vec<(&str, &str)> = rows
            .iter()
            .map(|row| (row.name.as_str(), row.state))
            .collect();
        assert_eq!(
            states,
            vec![("only-left.txt", "left"), ("same.txt", "same")],
            "{rows:?}"
        );
        let _ = std::fs::remove_dir_all(left.parent().expect("корень"));
    }

    #[test]
    fn hidden_equal_rows_disappear_and_differences_stay() {
        let (left, right) = dirs("hide");
        std::fs::write(left.join("same.txt"), b"abc").expect("файл");
        std::fs::write(right.join("same.txt"), b"abc").expect("файл");
        std::fs::write(left.join("diff.txt"), b"abc").expect("файл");
        std::fs::write(right.join("diff.txt"), b"abd").expect("файл");
        let rows = compare_dirs(&left, &right, false, true).expect("сравнение");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].state, "differs");
        assert!(rows[0].note.contains("байт 2"), "{}", rows[0].note);
        let _ = std::fs::remove_dir_all(left.parent().expect("корень"));
    }

    #[test]
    fn subfolders_are_walked_only_when_asked() {
        let (left, right) = dirs("deep");
        std::fs::write(left.join("sub/inner.txt"), b"abc").expect("файл");
        std::fs::write(right.join("sub/inner.txt"), b"abc").expect("файл");
        let flat = compare_dirs(&left, &right, false, false).expect("сравнение");
        assert!(
            flat.is_empty(),
            "без рекурсии вложенное не сравнивается: {flat:?}"
        );
        let deep = compare_dirs(&left, &right, true, false).expect("сравнение");
        assert_eq!(deep.len(), 1, "{deep:?}");
        assert!(
            deep[0].name.contains("sub"),
            "путь от корня: {}",
            deep[0].name
        );
        let _ = std::fs::remove_dir_all(left.parent().expect("корень"));
    }

    /// два имени, различающиеся только не-UTF-8 байтом, — две разные записи. Прежде ключом
    /// была строка с заменителем (`U+FFFD`), обе сливались в одну, и сравнение читало не ту запись:
    /// файлы с одинаковым содержимым попадали в «не отличается», хотя справа лежит другое имя.
    #[cfg(unix)]
    #[test]
    fn names_differing_by_a_raw_byte_stay_two_records() {
        use std::os::unix::ffi::OsStrExt;
        let (left, right) = dirs("raw-bytes");
        let one = std::ffi::OsStr::from_bytes(b"caf\xE9.txt");
        let two = std::ffi::OsStr::from_bytes(b"caf\xE8.txt");
        std::fs::write(left.join(one), b"same body").expect("левый");
        std::fs::write(right.join(two), b"same body").expect("правый");

        let rows = compare_dirs(&left, &right, false, true).expect("сравнение");
        let states: Vec<&str> = rows.iter().map(|row| row.state).collect();
        assert_eq!(
            states,
            vec!["right", "left"],
            "два разных имени — две записи (порядок — по байтам, `\\xE8` раньше `\\xE9`): {rows:?}"
        );
        // На экране оба показываются одинаково — это и есть цена «показа строкой», но адресация
        // по байтам уже разная, и содержимое читается у своей записи.
        assert_eq!(rows[0].name, rows[1].name, "показ строкой у обоих одинаков");
    }
}
