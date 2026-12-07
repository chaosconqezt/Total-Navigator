//! «Открыть терминал здесь»: системный терминал в каталоге панели.
//! Встроенного pty нет: терминал открывается средствами системы в нужном каталоге.
//! Это явная команда, поэтому используется `spawn`.

use std::path::Path;
use std::process::Command;
#[cfg(unix)]
use std::process::Stdio;

/// Программа, которая считается терминалом, и её аргумент «работать в каталоге». Список по порядку:
/// первый найденный и запускается. Ошибка запуска не прерывает перебор — следующий может быть живым.
fn candidates() -> &'static [(&'static str, &'static [&'static str])] {
    #[cfg(target_os = "macos")]
    {
        // `open -a Terminal <dir>` отдаёт каталог открывателю, а не программе.
        &[("open", &["-a", "Terminal"])]
    }
    #[cfg(target_os = "windows")]
    {
        // Новый `cmd` получает каталог через current_dir и остаётся интерактивным.
        // Не строим `cmd /C start ... cd <path>`: cmd повторно парсит путь как программу.
        &[("cmd", &["/K"])]
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        &[
            ("x-terminal-emulator", &["--working-directory"]),
            ("gnome-terminal", &["--working-directory"]),
            ("konsole", &["--workdir"]),
            ("xfce4-terminal", &["--working-directory"]),
            // У xterm нет универсального флага рабочего каталога: задаём его у процесса,
            // не передавая каталог как команду после `-e`.
            ("xterm", &[]),
        ]
    }
}

/// Открыть терминал в `dir`; возвращает имя запущенной программы. `Err` — ни один терминал не
/// нашёлся или все отказали: тогда команда отдаёт `error: no-terminal`, а не молчит.
pub fn open_terminal(dir: &Path) -> Result<String, String> {
    if !dir.is_dir() {
        return Err(format!("not-a-directory: {}", dir.display()));
    }
    let mut last = String::from("no-terminal");
    for (program, args) in candidates() {
        let mut command = Command::new(program);
        command.args(*args).current_dir(dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // Отдельная консоль; `current_dir` задаётся системным вызовом, а не текстом `cd`.
            command.creation_flags(0x0000_0010); // CREATE_NEW_CONSOLE
        }
        #[cfg(unix)]
        if *program != "xterm" {
            command.arg(dir);
        }
        // На Windows новая консоль должна сохранить свои интерактивные stdin/stdout.
        // POSIX-открыватели и терминалы не должны удерживать каналы `tn-tui`.
        #[cfg(unix)]
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match command.spawn() {
            Ok(_child) => return Ok((*program).to_string()),
            Err(error) => last = format!("no-terminal: {program}: {error}"),
        }
    }
    Err(last)
}

/// Есть ли чем открыть терминал — для теста и для `state`.
pub fn terminal_available() -> bool {
    candidates().iter().any(|(program, _)| which(program))
}

/// Найти программу в `PATH` (без новых зависимостей).
///
/// Проверка зеркалит разрешение запуска: на Unix нужен бит исполняемости
/// (execvp неисполняемые файлы пропускает и идёт дальше по `PATH`), на Windows
/// расширение отбирается по `PATHEXT`. Иначе `terminal_available` говорил бы
/// «есть», а `spawn` этого кандидата пропускал бы. Сам запуск по-прежнему
/// идёт голым именем: `PATH` — окружение пользователя (R9).
fn which(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let pathext =
        std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    find_in_path(program, &path, &pathext)
}

#[allow(unused_variables)]
fn find_in_path(program: &str, path: &std::ffi::OsStr, pathext: &str) -> bool {
    std::env::split_paths(path).any(|dir| {
        if executable_file(&dir.join(program)) {
            return true;
        }
        #[cfg(windows)]
        let by_ext = pathext.split(';').any(|ext| {
            let ext = ext.trim();
            !ext.is_empty() && executable_file(&dir.join(format!("{program}{ext}")))
        });
        #[cfg(not(windows))]
        let by_ext = false;
        by_ext
    })
}

/// Обычный исполняемый файл по этому пути. На Unix исполняемость — бит в правах;
/// на Windows расширение уже отобрано вызывающим (`PATHEXT`), достаточно файла.
fn executable_file(candidate: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(candidate) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = true;
    executable
}


#[cfg(test)]
mod find_tests {
    use super::find_in_path;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tn-terminal-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("временный каталог");
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_non_executable_namesake_in_path_does_not_count() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = temp_dir("unix");
        let fake = dir.join("x-terminal-emulator");
        std::fs::write(&fake, b"#!/bin/sh\n").expect("подложный терминал");
        assert!(
            !find_in_path("x-terminal-emulator", dir.as_os_str(), ""),
            "без бита исполняемости spawn кандидата пропустит"
        );
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        assert!(
            find_in_path("x-terminal-emulator", dir.as_os_str(), ""),
            "исполняемый кандидат найден"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn pathext_extension_counts_on_windows() {
        let dir = temp_dir("windows");
        std::fs::write(dir.join("cmd.exe"), b"fake").expect("подложный cmd");
        assert!(
            find_in_path("cmd", dir.as_os_str(), ".COM;.EXE;.CMD"),
            "cmd.exe находится по PATHEXT"
        );
        assert!(
            !find_in_path("cmd", dir.as_os_str(), ".BAT"),
            "расширения вне PATHEXT не считаются"
        );
        assert!(!find_in_path("missing", dir.as_os_str(), ".EXE"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::candidates;

    #[test]
    fn cmd_terminal_does_not_receive_a_path_as_shell_code() {
        let (program, args) = candidates()[0];
        assert_eq!(program, "cmd");
        assert_eq!(args, ["/K"]);
    }
}
