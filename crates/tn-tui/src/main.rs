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



/// Предел одной строки протокола в байтах (включая перевод строки): команды
/// с путями и JSON-массивы целей укладываются с запасом, а строка на сотни
/// мегабайт не превращается в память процесса до всякого разбора (R10).
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Прочитать одну строку с потолком.
/// `None` — конец ввода или ошибка чтения/UTF-8 (прежняя семантика `lines()`:
/// цикл завершается); `Some(Err(()))` — строка длиннее `cap`, её остаток
/// вычитан до перевода строки, чтобы хвост не стал «следующей командой».
fn read_capped_line(reader: &mut impl BufRead, cap: usize) -> Option<Result<String, ()>> {
    let mut bytes = Vec::new();
    let mut limited = std::io::Read::take(&mut *reader, cap as u64 + 1);
    let read = limited.read_until(b'\n', &mut bytes).ok()?;
    if read == 0 {
        return None;
    }
    if bytes.len() > cap {
        // Хвост строки вычитывается, только если её перевод строки не попал в
        // прочитанные `cap + 1` байт: иначе следующий `\n` принадлежит уже
        // следующей команде, и вычитывать до него значило бы её съесть.
        if bytes.last() != Some(&b'\n') {
            // `fill_buf`/`consume` двигают ровно до `\n`: `read` по 8 КиБ
            // захватил бы и начало следующей команды.
            loop {
                let chunk = match reader.fill_buf() {
                    Ok(chunk) => chunk,
                    Err(_) => break,
                };
                if chunk.is_empty() {
                    break;
                }
                match chunk.iter().position(|byte| *byte == b'\n') {
                    Some(index) => {
                        let take = index + 1;
                        reader.consume(take);
                        break;
                    }
                    None => {
                        let len = chunk.len();
                        reader.consume(len);
                    }
                }
            }
        }
        return Some(Err(()));
    }
    match String::from_utf8(bytes) {
        Ok(text) => Some(Ok(text)),
        Err(_) => None,
    }
}

#[cfg(test)]
mod line_tests {
    use super::read_capped_line;
    use std::io::Cursor;

    #[test]
    fn a_line_at_the_cap_is_read_and_one_over_is_refused_and_drained() {
        let mut reader = Cursor::new("12345678\n123456789\nnext\n".to_string());
        assert_eq!(
            read_capped_line(&mut reader, 9),
            Some(Ok("12345678\n".to_string()))
        );
        assert_eq!(read_capped_line(&mut reader, 9), Some(Err(())));
        // Хвост длинной строки вычитан: следующая команда читается с начала.
        assert_eq!(
            read_capped_line(&mut reader, 9),
            Some(Ok("next\n".to_string()))
        );
        assert_eq!(read_capped_line(&mut reader, 9), None);
    }
}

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
    let mut input = stdin.lock();

    loop {
        let line = match read_capped_line(&mut input, MAX_LINE_BYTES) {
            None => break,
            Some(Err(())) => {
                let _ = writeln!(out, "error: line-too-long");
                let _ = writeln!(out, ".");
                let _ = out.flush();
                continue;
            }
            Some(Ok(line)) => line,
        };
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
        // точку `.` и выход.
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
