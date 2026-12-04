//! «Открыть терминал здесь»: системный терминал в каталоге панели.
//! pty не делается (решение пользователя): мы не рисуем терминал внутри окна, а просим систему
//! открыть её обычный терминал в нужном каталоге. Вызов — явная команда человека, `spawn` уместен.

use std::path::Path;
use std::process::{Command, Stdio};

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
        // `cmd /C start` открывает новое окно; `/K cd /d` оставляет его живым.
        &[("cmd", &["/C", "start", "cmd", "/K", "cd", "/d"])]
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
        if *program != "xterm" {
            command.arg(dir);
        }
        // Окно терминала не должно держать наши каналы: иначе `tn-tui` ждал бы
        // закрытия чужого окна.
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
