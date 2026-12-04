//! «Открыть терминал здесь»: системный терминал в каталоге панели.
//! pty не делается (решение пользователя): мы не рисуем терминал внутри окна, а просим систему
//! открыть её обычный терминал в нужном каталоге. Вызов — явная команда человека, `spawn` уместен.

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
fn which(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(program);
        candidate.is_file()
            || std::path::Path::new(&format!("{}.exe", candidate.display())).is_file()
    })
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
