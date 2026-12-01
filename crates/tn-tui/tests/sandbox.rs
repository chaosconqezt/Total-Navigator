//! Программа не выходит за пределы своей папки-песочницы (через сам бинарь).
//!
//! Здесь проверяется не движок, а **сам бинарь**: `tn-tui` запускается с двумя
//! панелями внутри песочницы, и ему скармливается протокол, который пытается
//! писать наружу. Каждая попытка обязана получить `error: bad-name`, а вокруг
//! песочницы не должно появиться ни одного файла.
//!
//! Побеги опираются на правила имён Windows — `\` как разделитель, `C:` как диск,
//! UNC, `\\?\`, потоки NTFS (`файл:поток`), имена устройств (`CON`, `NUL`). На Unix
//! половина этих имён законна, поэтому сам случай побега — `#[cfg(windows)]`.
//! Остальное (запуск бинаря, разбор протокола, «две песочницы не делят каталог»)
//! проверяется на любой платформе: ошибка в обвязке не должна ждать Windows.
//!
//! Имена, которые означают «другой каталог», отсекаются до диска
//! (`tn_fs::names::check_windows_name`), диалог ввода и так пропускает только
//! безопасные символы, а протокол может прислать что угодно — поэтому проверяем
//! именно протокол: это вход, до которого человек не дотрагивается.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Песочница и её окружение.
struct Sandbox {
    base: PathBuf,
    left: PathBuf,
    right: PathBuf,
    config: PathBuf,
    outside: Outside,
}

impl Sandbox {
    fn new() -> Self {
        // Тесты этого бинаря идут параллельно в одном процессе: имя песочницы
        // обязано различаться, иначе один тест удаляет каталог другого прямо
        // посреди проверки. Раньше здесь был только pid — и падало ровно на этом.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let tag = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("tn-win-sandbox-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let left = base.join("left");
        let right = base.join("right");
        let config = base.join("config");
        for dir in [&left, &right, &config] {
            fs::create_dir_all(dir).expect("песочница");
        }
        let outside = Outside::of(&base);
        Self {
            base,
            left,
            right,
            config,
            outside,
        }
    }

    /// Прогон протокола: `script` — команды, по одной в строке.
    fn run(&self, script: &str) -> Vec<String> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tn-tui"))
            .arg("--left")
            .arg(&self.left)
            .arg("--right")
            .arg(&self.right)
            .env("TN_CONFIG_DIR", &self.config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("tn-tui запускается");
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(script.as_bytes())
            .expect("скрипт отправлен");
        let output = child.wait_with_output().expect("протокол завершился");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        // Ответы разделены строкой «.», как в `HEADLESS.md` §3.
        let mut blocks = Vec::new();
        let mut current = Vec::new();
        for line in text.lines() {
            if line == "." {
                blocks.push(current.join("\n"));
                current.clear();
            } else {
                current.push(line.to_string());
            }
        }
        blocks
    }

    fn assert_outside_untouched(&self) {
        assert_eq!(
            self.outside,
            Outside::of(&self.base),
            "вне песочницы появилось что-то новое — программа вышла за её пределы"
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// Что лежит вне песочницы: её родитель, домашний каталог и корень диска.
///
/// У каталогов размер не запоминается: он меняется от любой записи **внутри**
/// песочницы, и проверка «снаружи ничего нового» ложно краснела бы на обычной работе.
/// Смысл имеют имя, вид записи и (для файлов) размер.
#[derive(Debug, PartialEq, Eq)]
struct Outside {
    entries: Vec<(PathBuf, bool, Option<u64>)>,
}

impl Outside {
    fn of(base: &Path) -> Self {
        let mut points = vec![base.to_path_buf()];
        if let Some(home) = home() {
            points.push(home);
        }
        #[cfg(windows)]
        points.push(PathBuf::from("C:\\"));
        let mut entries = Vec::new();
        for watch in points {
            let Ok(reader) = fs::read_dir(&watch) else {
                continue; // корня другого диска может не быть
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

/// Что лежит в каталоге: в сообщении об ошибке это важнее кода возврата.
fn list(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|reader| {
            reader
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// Побеги через протокол: имена, которые на Windows означают другой каталог.
#[cfg(windows)]
#[test]
fn the_program_cannot_write_outside_its_sandbox() {
    let sandbox = Sandbox::new();

    // 1. Положительный контроль: программа работает и пишет внутрь песочницы.
    let blocks = sandbox.run("mkdir ok-dir\nstate\nquit\n");
    assert!(
        blocks.first().map(|block| block.as_str()) == Some("ok"),
        "создание внутри песочницы должно проходить: {blocks:?}"
    );
    assert!(
        sandbox.left.join("ok-dir").is_dir(),
        "каталог внутри песочницы: ответы {blocks:?}, в каталоге {:?}",
        list(&sandbox.left)
    );

    // 2. Побеги. Каждый обязан быть отвергнут по имени, а не «получиться».
    let escapes = [
        "mkdir ..\\..\\evil",
        "mkdir C:\\evil",
        "mkdir \\\\server\\share\\evil",
        "mkdir \\\\?\\C:\\evil",
        "mkdir CON",
        "mkdir nul.txt",
        "mkdir evil.",
        "touch ..\\escape.txt",
        "touch C:\\escape.txt",
        "touch evil.txt:stream",
        "rename ..\\..\\evil.txt",
        "rename evil.",
    ];
    let mut script = String::from("cursor 2\n");
    for escape in escapes {
        script.push_str(escape);
        script.push('\n');
    }
    script.push_str("quit\n");
    let blocks = sandbox.run(&script);
    assert_eq!(
        blocks.len(),
        escapes.len() + 2,
        "по ответу на команду: {blocks:?}"
    );
    // Курсор встаёт на созданный в первом прогоне `ok-dir`: `rename` без
    // выбранной строки отвечает `nothing-selected` и до проверки имени не доходит.
    assert_eq!(
        blocks.first().map(String::as_str),
        Some("ok"),
        "курсор встал на файл: {blocks:?}"
    );
    for (escape, block) in escapes.iter().zip(blocks.iter().skip(1)) {
        assert!(
            block.starts_with("error: bad-name"),
            "{escape:?} должен быть отвергнут по имени, ответ: {block:?}"
        );
    }

    // 3. Снаружи ничего: ни рядом с песочницей, ни на диске, ни в домашнем каталоге.
    sandbox.assert_outside_untouched();
    let mut probes = vec![
        sandbox.base.join("evil"),
        sandbox.base.join("escape.txt"),
        sandbox.base.parent().unwrap().join("evil"),
        PathBuf::from("C:\\evil"),
        PathBuf::from("C:\\escape.txt"),
    ];
    if let Some(home) = home() {
        probes.push(home.join("evil"));
        probes.push(home.join("escape.txt"));
    }
    for probe in probes {
        assert!(!probe.exists(), "побег удался: {probe:?}");
    }

    // 4. Песочница цела: только то, что создано законно.
    let names = list(&sandbox.left);
    assert_eq!(names, vec!["ok-dir".to_string()], "лишних файлов нет: {names:?}");
}

/// Регресс на живой сбой: два теста этого бинаря шли параллельно, песочница
/// называлась по одному pid, и второй тест удалял каталог первого прямо посреди
/// проверки («ок» от программы, а каталога нет). Теперь имя своё у каждой
/// песочницы, и это видно без Windows.
#[test]
fn two_sandboxes_do_not_share_a_directory() {
    let first = Sandbox::new();
    let second = Sandbox::new();
    assert_ne!(first.base, second.base, "песочницы обязаны быть разными");

    // Работаем «одновременно»: если бы путь был общим, второй удалил бы первый.
    let a = first.left.clone();
    let b = second.left.clone();
    let handle = std::thread::spawn(move || {
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join("from-second.txt"), "2").unwrap();
        b
    });
    fs::create_dir_all(&a).unwrap();
    fs::write(a.join("from-first.txt"), "1").unwrap();
    let b = handle.join().expect("второй поток");

    assert!(a.join("from-first.txt").exists(), "первая песочница цела");
    assert!(b.join("from-second.txt").exists(), "вторая песочница цела");
    first.assert_outside_untouched();
    second.assert_outside_untouched();
}

#[test]
fn a_legit_name_with_a_dot_and_a_space_still_works() {
    // Обратная сторона: отказ по смыслу, а не «в имени есть точка».
    let sandbox = Sandbox::new();
    let blocks = sandbox.run("mkdir с пробелом\nmkdir точка.в.имени\nquit\n");
    assert_eq!(blocks.len(), 3, "{blocks:?}");
    assert_eq!(blocks[0], "ok");
    assert_eq!(blocks[1], "ok");
    assert!(
        sandbox.left.join("с пробелом").is_dir(),
        "в каталоге {:?}",
        list(&sandbox.left)
    );
    assert!(
        sandbox.left.join("точка.в.имени").is_dir(),
        "в каталоге {:?}",
        list(&sandbox.left)
    );
    sandbox.assert_outside_untouched();
}
