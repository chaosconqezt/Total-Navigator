//! Скрипты проверок не должны знать про машину, на которой их писали.
//!
//! Поводом был живой прогон: `scripts/audit-io.sh` по умолчанию искал бинарь по
//! пути из песочницы (`/var/tmp/...`) и требовал `apt-get`, поэтому на чужом
//! дистрибутиве он не запускался вовсе. Тест держит два правила:
//!
//! 1. в скриптах нет абсолютных путей чужих машин и хардкода `target/…` как
//!    места, где «должен» лежать бинарь;
//! 2. каждый скрипт начинается с шебанга и исполняемый — иначе он «есть», но
//!    не запускается, а это тот же обман, что и путь из песочницы.

// Тест имеет право на `unwrap`/`expect`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    // `CARGO_MANIFEST_DIR` = crates/tn-tui
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("корень рабочего пространства")
        .to_path_buf()
}

fn scripts() -> Vec<PathBuf> {
    let dir = workspace_root().join("scripts");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("каталог scripts")
        .map(|entry| entry.expect("запись каталога").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "sh"))
        .collect();
    found.sort();
    assert!(!found.is_empty(), "в scripts/ нет ни одного скрипта");
    found
}

#[test]
fn scripts_do_not_depend_on_the_machine_they_were_written_on() {
    for path in scripts() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
        let text = std::fs::read_to_string(&path).expect("скрипт читается");

        assert!(
            !text.contains("/var/tmp"),
            "{name}: путь песочницы в скрипте — на другой машине его нет"
        );
        assert!(
            !text.contains("target/debug/tn-") && !text.contains("target/release/tn-"),
            "{name}: бинарь по угаданному пути; путь надо спрашивать у cargo"
        );

        // Каталог сборки задаёт человек: скрипт, который запускает наш бинарь,
        // обязан спросить путь у cargo (у `deny.sh` бинаря нет — проверять нечего).
        let launches_our_binary = text.contains("--left") || text.contains("tn-app --features gui");
        if launches_our_binary {
            assert!(
                text.contains("message-format=json") || text.contains("cargo run"),
                "{name}: путь к бинарю берётся не из ответа cargo"
            );
        }
    }
}

#[test]
fn scripts_are_runnable_and_say_what_they_need() {
    for path in scripts() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("?");
        let text = std::fs::read_to_string(&path).expect("скрипт читается");
        let first = text.lines().next().unwrap_or_default();
        assert!(
            first.starts_with("#!"),
            "{name}: без шебанга скрипт не запускается напрямую"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).expect("метаданные").permissions().mode();
            assert!(mode & 0o111 != 0, "{name}: нет бита исполнения");
        }
    }

    // Аудит I24 зависит от strace: если его нет, скрипт обязан сказать, что
    // поставить, для разных дистрибутивов, а не молча упасть или притвориться «ок».
    let audit = std::fs::read_to_string(workspace_root().join("scripts/audit-io.sh"))
        .expect("audit-io.sh");
    assert!(audit.contains("pacman -S strace"), "нет подсказки для Arch-подобных");
    assert!(audit.contains("apt-get install -y strace"), "нет подсказки для Debian-подобных");
    assert!(audit.contains("exit 3"), "пропуск без strace должен быть виден кодом возврата");
}

/// Фильтр аудита I24 проверяется без strace: на живом прогоне первым делом
/// всплыл `openat("/usr/share/locale/locale.alias")` — его читает glibc
/// (`setlocale`), а не наш код, и перенести этот вызов «в поток» нельзя.
/// Тест держит обе стороны: системные данные пропускаются, данные пользователя нет.
///
/// Только Unix: `audit-io.sh` — POSIX-скрипт для `strace`, а на Windows `bash`
/// из PATH может оказаться заглушкой. Содержимое скрипта проверяется выше и там.
#[cfg(unix)]
mod audit_filter {
    use super::*;
    use std::process::Command;

    struct Log {
        dir: PathBuf,
        src: PathBuf,
        dst: PathBuf,
        path: PathBuf,
    }

    impl Log {
        fn new(name: &str, body: impl Fn(&PathBuf, &PathBuf) -> Vec<String>) -> Self {
            let dir = std::env::temp_dir().join(format!("tn-audit-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("src")).expect("каталог src");
            std::fs::create_dir_all(dir.join("dst")).expect("каталог dst");
            let src = dir.join("src");
            let dst = dir.join("dst");
            let mut lines = body(&src, &dst).join("\n");
            lines.push('\n');
            let path = dir.join("audit.log");
            std::fs::write(&path, lines).expect("лог");
            Self {
                dir,
                src,
                dst,
                path,
            }
        }

        /// `analyse` скрипта: анализ готового лога, без strace и без бинаря.
        fn analyse(&self) -> std::process::Output {
            Command::new("bash")
                .arg(workspace_root().join("scripts/audit-io.sh"))
                .env("TN_AUDIT_LOG", &self.path)
                .env("TN_AUDIT_SRC", &self.src)
                .env("TN_AUDIT_DST", &self.dst)
                .env("TN_CONFIG_DIR", self.dir.join("config"))
                .output()
                .expect("скрипт запускается")
        }
    }

    impl Drop for Log {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn system_locale_reads_are_named_exceptions_not_failures() {
        // Ровно строка из живой машины плюс свой конфиг: оба исключены, воркеры на месте.
        let log = Log::new("ok", |src, dst| {
            let lines = vec![
                "100 openat(AT_FDCWD, \"/usr/share/locale/locale.alias\", O_RDONLY|O_CLOEXEC) = 3"
                    .to_string(),
                "100 openat(AT_FDCWD, \"/usr/share/zoneinfo/Europe/Amsterdam\", O_RDONLY) = 4"
                    .to_string(),
                "101 openat(AT_FDCWD, \"{src}/big2.bin\", O_RDONLY) = 7".replace("{src}", &src.display().to_string()),
                "101 openat(AT_FDCWD, \"{dst}/.tn-part-1\", O_WRONLY|O_CREAT) = 8".replace("{dst}", &dst.display().to_string()),
                "102 openat(AT_FDCWD, \"{src}\\, O_DIRECTORY) = 9".replace("{src}", &src.display().to_string()),
            ];
            lines
        });
        let out = log.analyse();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "аудит не должен падать: {text}");
        assert!(text.contains("исключено поимённо"), "исключения должны быть видны: {text}");
        assert!(text.contains("locale.alias"), "и названы: {text}");
    }

    #[test]
    fn a_user_file_opened_by_the_interface_thread_is_still_a_failure() {
        let log = Log::new("fail", |src, dst| {
            let lines = vec![
                "100 openat(AT_FDCWD, \"/usr/share/locale/locale.alias\", O_RDONLY) = 3".to_string(),
                format!("100 openat(AT_FDCWD, \"{}/secret.txt\", O_RDONLY) = 6", src.display()),
                format!("101 openat(AT_FDCWD, \"{}/big1.bin\", O_RDONLY) = 7", src.display()),
                format!("102 openat(AT_FDCWD, \"{}\\, O_DIRECTORY) = 8", dst.display()),
            ];
            lines
        });
        let out = log.analyse();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success(), "должен быть провал: {text}");
        assert!(text.contains("ПРОВАЛ"), "{text}");
        assert!(text.contains("secret.txt"), "нарушитель должен быть назван: {text}");
    }
}

/// Таймер на каждый шаг и один повтор после таймаута — правило песочницы
/// (`docs/SANDBOX.md`). Без повтора холодная сборка окна (~7 минут) каждый раз
/// выглядела бы красной, а без таймера — вешала прогон.
#[test]
fn the_check_script_puts_a_timer_on_every_step_and_retries_a_timeout() {
    let path = workspace_root().join("scripts/check.sh");
    let text = std::fs::read_to_string(&path).expect("check.sh читается");

    assert!(
        text.contains("TN_TIMEOUT"),
        "предел шага должен быть настраиваемым (TN_TIMEOUT)"
    );
    assert!(
        text.contains("timeout \"$TN_TIMEOUT\" \"$@\""),
        "каждый шаг идёт под таймером, а не «как получится»"
    );
    assert!(
        text.contains("-eq 124"),
        "срезанный таймером шаг (124) отличается от ошибки сборки"
    );
    assert!(
        text.contains("RETRY"),
        "после таймаута шаг повторяется: второй прогон идёт по горячему кэшу"
    );
    assert!(
        text.contains("не проверено"),
        "два таймаута подряд — «не проверено», а не «зелёное»"
    );
    assert!(
        text.contains("docs/SANDBOX.md"),
        "правило названо документом, а не только кодом"
    );
}

