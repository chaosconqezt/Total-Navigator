//! `tn-tui` — headless-протокол Total Navigator (docs/HEADLESS.md).
//! Построчный stdin → ответ → строка `.`. Никакого терминала, никакого GPUI: так поведение
//! проверяется скриптом и агентом.

// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod protocol;

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use tn_shell::Shell;

use protocol::Control;



fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut left = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut right = left.clone();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--left" if index + 1 < args.len() => {
                left = PathBuf::from(&args[index + 1]);
                index += 2;
            }
            "--right" if index + 1 < args.len() => {
                right = PathBuf::from(&args[index + 1]);
                index += 2;
            }
            other => {
                eprintln!("tn-tui: неизвестный аргумент {other}");
                std::process::exit(2);
            }
        }
    }

    // Буфер обмена в протоколе. По умолчанию `NullClipboard`: у `tn-tui` нет окна и нет повода лезть в
    // буфер системы, поэтому «Копировать имена в буфер» отвечает `error: no-clipboard` — как на машине без
    // сессии. `TN_CLIPBOARD=memory` подставляет буфер в памяти: так агент проверяет, **что** легло в буфер.
    let mut shell = match Shell::new_at(&left, &right) {
        Ok(shell) => {
            if std::env::var("TN_CLIPBOARD").is_ok_and(|value| value == "memory") {
                shell.with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()))
            } else {
                shell
            }
        }
        Err(error) => {
            eprintln!("tn-tui: {}: {error}", error.code());
            std::process::exit(1);
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (command, rest) = match line.split_once(' ') {
            Some((command, rest)) => (command, rest.trim()),
            None => (line, ""),
        };
        // Очередь двигается перед любой командой: `state`, `screen` и `status`
        // обязаны показывать прогресс на сейчас, а не на прошлую команду.
        shell.tick();
        // Команда — в двери протокола (`protocol`): цикл знает только ввод,
        // точку `.` и выход. Разделение захода 34: было одной функцией на 1098 строк.
        if protocol::handle(&mut shell, &mut out, command, rest) == Control::Quit {
            break;
        }
        let _ = writeln!(out, ".");
        let _ = out.flush();
        if shell.has_quit() {
            break;
        }
    }
}
