//! Программа не выходит за пределы своей папки-песочницы.
//!
//! Правило (`FS-SAFETY.md` §2): всё, что менеджер создаёт и переименовывает,
//! лежит в каталоге, который ему дали. Выход возможен только одним способом —
//! через *имя*, которое означает другой каталог: `..`, `../..`, абсолютный путь,
//! UNC, `\\?\`, `C:относительный`, поток NTFS (`файл:поток`) и прочее. Такие имена
//! обязаны быть отвергнуты до диска, поэтому проверка идёт по двум уровням:
//!
//! 1. `names::check_*` — чистая функция, отказывает до единого системного вызова;
//! 2. `ops::create_dir` / `create_file` / `rename_in_place` — с ней же, но уже
//!    у диска: после отказа в песочнице и **рядом** с ней ничего не появляется.
//!
//! Тест сторожит оба уровня и не зависит от платформы: набор имён с побегами
//! одинаковый, а часть про `\` проверяется только там, где он разделитель.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use tn_fs::ops::{self, CancelToken, ConflictPolicy, NameRules};
use tn_fs::FsError;

/// Песочница: каталог во временной папке и знание о том, что вокруг неё.
struct Sandbox {
    /// Каталог, которого не должно касаться ничего, кроме песочницы.
    base: PathBuf,
    root: PathBuf,
    outside: Outside,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("tn-sandbox-{tag}-{}-{id}", std::process::id()));
        let root = base.join("sandbox");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(root.join("left")).expect("песочница");
        fs::create_dir_all(root.join("right")).expect("песочница");
        // Снимок «вне» берётся после создания песочницы и её родителя.
        let outside = Outside::of(&base);
        Self { base, root, outside }
    }

    fn left(&self) -> PathBuf {
        self.root.join("left")
    }

    fn right(&self) -> PathBuf {
        self.root.join("right")
    }

    /// Всё, что тест создал, обязано лежать здесь.
    fn assert_inside(&self, path: &Path, what: &str) {
        assert!(
            path.starts_with(&self.root),
            "{what}: {path:?} вне песочницы {:?}",
            self.root
        );
    }

    /// Список того, что лежит вне песочницы, не изменился.
    fn assert_outside_untouched(&self) {
        assert_eq!(
            self.outside,
            Outside::of(&self.base),
            "вне песочницы что-то изменилось — программа вышла за её пределы"
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// Что лежит вне песочницы: её собственный родитель (в нём не должно появиться
/// ничего, кроме `sandbox`) и домашний каталог человека, а на Windows ещё и
/// корень диска. Сравнивается верхний уровень — этого достаточно, чтобы заметить
/// «создалось рядом», и это дёшево.
///
/// Сама временная папка не сравнивается: параллельные тесты этого же бинаря
/// создают там свои каталоги, и такая проверка ловила бы соседей, а не побег.
///
/// У каталогов размер не запоминается: он меняется от записи **внутри** песочницы,
/// и проверка ложно краснела бы на обычной работе.
#[derive(Debug, PartialEq, Eq)]
struct Outside {
    entries: Vec<(PathBuf, bool, Option<u64>)>,
}

impl Outside {
    fn of(base: &Path) -> Self {
        let mut points = vec![base.to_path_buf()];
        if let Some(home) = home_dir() {
            points.push(home);
        }
        #[cfg(windows)]
        points.push(PathBuf::from("C:\\"));
        let mut entries = Vec::new();
        for watch in points {
            let Ok(reader) = fs::read_dir(&watch) else {
                continue;
            };
            for entry in reader.flatten() {
                let meta = entry.metadata().ok();
                let is_dir = meta.as_ref().map(|meta| meta.is_dir()).unwrap_or(false);
                let size = meta.as_ref().filter(|_| !is_dir).map(|meta| meta.len());
                entries.push((entry.path(), is_dir, size));
            }
        }
        entries.sort();
        Self { entries }
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// Имена, которые означают «другой каталог». Одинаково опасны на любой платформе;
/// часть с `\` и устройствами имеет смысл только на Windows.
fn escapes() -> Vec<&'static str> {
    let mut names = vec![".", "..", "../..", "../evil", "/tmp/evil", "/evil"];
    if cfg!(windows) {
        names.extend([
            "..\\..\\evil",
            "sub\\evil",
            "C:\\evil",
            "C:evil",
            "\\\\server\\share\\evil",
            "\\\\?\\C:\\evil",
            "\\\\.\\PhysicalDrive0",
            "evil.txt:stream",
            "CON",
            "nul.txt",
            "evil.",
            "evil ",
        ]);
    }
    names
}

fn marker(tag: &str) -> String {
    format!("tn-escape-{tag}-{}", std::process::id())
}

#[test]
fn every_write_lands_inside_the_sandbox() {
    let sandbox = Sandbox::new("inside");
    let left = sandbox.left();
    let right = sandbox.right();

    let dir = ops::create_dir(&left, "folder").expect("каталог создаётся");
    sandbox.assert_inside(&dir, "create_dir");

    let file = ops::create_file(&left, "note.txt").expect("файл создаётся");
    sandbox.assert_inside(&file, "create_file");

    let renamed = ops::rename_in_place(&file, "renamed.txt").expect("переименование");
    sandbox.assert_inside(&renamed, "rename");
    assert!(left.join("renamed.txt").exists());
    assert!(!left.join("note.txt").exists());

    fs::write(&renamed, "данные").unwrap();
    let report = ops::copy(
        std::slice::from_ref(&renamed),
        &right,
        ConflictPolicy::Ask,
        &CancelToken::new(),
    )
    .expect("копия");
    assert_eq!(report.files, 1);
    assert!(right.join("renamed.txt").exists());

    // Контроль: обычная работа прошла, и всё созданное — внутри песочницы.
    for entry in fs::read_dir(&sandbox.root).unwrap().flatten() {
        sandbox.assert_inside(&entry.path(), "содержимое песочницы");
    }
    sandbox.assert_outside_untouched();
}

#[test]
fn names_that_would_escape_are_refused_before_the_disk() {
    let sandbox = Sandbox::new("escape");
    let left = sandbox.left();
    let victim = ops::create_file(&left, "victim.txt").expect("файл");
    let tag = marker("names");

    for name in escapes() {
        // Уровень 1: чистая проверка. Отказ — до любого системного вызова.
        let rules = if cfg!(windows) {
            NameRules::Windows
        } else {
            NameRules::Unix
        };
        assert!(
            tn_fs::names::check_name(name).is_err(),
            "check_name пропустил {name:?}"
        );

        // Уровень 2: у диска. Ошибка именно про имя, а не «уже существует»
        // или «нет такого»: иначе отказ был бы случайным.
        for result in [
            ops::create_dir_with(&left, name, rules),
            ops::create_file_with(&left, name, rules),
            ops::rename_in_place(&victim, name),
        ] {
            match result {
                Err(FsError::BadName { .. }) => {}
                other => panic!("{name:?} должен быть отвергнут по имени, пришло {other:?}"),
            }
        }
    }

    // Ни рядом с песочницей, ни на уровень выше ничего не появилось.
    sandbox.assert_outside_untouched();
    let mut probes = vec![
        sandbox.root.join(&tag),
        sandbox.base.join(&tag),
        sandbox.base.join("evil"),
    ];
    if let Some(home) = home_dir() {
        probes.push(home.join("evil"));
    }
    for probe in probes {
        assert!(!probe.exists(), "побег удался: {:?}", probe);
    }

    // Песочница цела: жертва на месте, лишних записей нет.
    assert!(left.join("victim.txt").exists(), "исходный файл не тронут");
    let names: Vec<String> = fs::read_dir(&left)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["victim.txt".to_string()], "лишних файлов нет: {names:?}");
}

#[test]
fn an_honest_name_that_looks_scary_still_works() {
    // Обратная сторона правила: точки внутри имени и пробелы — обычное дело,
    // отказ должен быть по смыслу, а не «в строке есть точка».
    let sandbox = Sandbox::new("honest");
    let left = sandbox.left();
    for name in ["...txt", "точка.в.имени.txt", "с пробелом.txt", "-dash.txt"] {
        let path = ops::create_file(&left, name).unwrap_or_else(|error| panic!("{name}: {error:?}"));
        sandbox.assert_inside(&path, name);
        assert!(path.exists(), "{name}");
    }
    sandbox.assert_outside_untouched();
}

#[cfg(windows)]
#[test]
fn windows_case_alias_does_not_create_a_second_entry() {
    // Windows не различает регистр: `SUB` и `sub` — одна запись. Создание второй
    // обязано быть ошибкой, иначе «копия» тихо ляжет поверх.
    let sandbox = Sandbox::new("case");
    let left = sandbox.left();
    ops::create_dir(&left, "sub").expect("каталог");
    match ops::create_dir(&left, "SUB") {
        Err(FsError::AlreadyExists { .. }) => {}
        other => panic!("ожидалось «уже существует», пришло {other:?}"),
    }
    assert_eq!(fs::read_dir(&left).unwrap().count(), 1, "запись одна");
}
