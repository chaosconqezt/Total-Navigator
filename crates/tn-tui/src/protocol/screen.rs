//! Экран и состояние — семья дверей протокола (`docs/HEADLESS.md` §3).
//!
//! `screen`, `frame`, `state`, `status`, `stats`, `bottombar`, `poll`: то, что агент
//! читает, чтобы понять «где я» и «что происходит сейчас». Поведение здесь не живёт —
//! только разбор строки и вызов двери модели.

use super::*;

/// Двери семьи «Экран и состояние».
pub(super) fn handle(
    shell: &mut Shell,
    out: &mut impl Write,
    command: &str,
    rest: &str,
) -> Option<Control> {
    match command {
        "screen" => {
            // Экран — это то, что человек увидит сейчас, а не на прошлом
            // тике: перечитывание после операции асинхронное (I24), и без
            // ожидания `screen` показывал бы каталог до операции.
            shell.settle_scans();
            let _ = write!(out, "{}", shell.render_opts(rest == "--sizes"));
        }
        // Рама окна: та же раскладка, но в границах заданной ширины. `frame`
        // без числа — 80 колонок. Этим и проверяется, что кнопки на месте:
        // полоса кнопок — последняя строка тела, значения — с одного столбца.
        "frame" => {
            shell.settle_scans();
            // Ширина рамы — число колонок, а не запрос памяти: `frame 1000000000`
            // строил строку в гигабайт из скрипта. Тот же предел, что у окна
            // (`window_rows`), — 500 колонок.
            let width = rest.trim().parse::<usize>().unwrap_or(80).clamp(1, 500);
            let _ = write!(out, "{}", shell.render_frame(width));
        }
        "state" => {
            // Дожидаемся чтения каталогов: агент спрашивает состояние, а не
            // «что успело прийти». Файловые вызовы при этом делает поток чтения.
            shell.settle_scans();
            let _ = writeln!(out, "{}", shell.state_json());
        }
        "status" => {
            shell.settle_scans();
            let _ = writeln!(out, "{}", shell.render().lines().last().unwrap_or(""));
        }
        "stats" => {
            let stats = shell.stats();
            let _ = writeln!(
                out,
                "scans={} navigations={} entries={} errors={} stale={} batches={}",
                stats.scans,
                stats.navigations,
                stats.entries_seen,
                stats.errors,
                stats.stale,
                stats.batches
            );
        }
        "bottombar" => {
            let _ = writeln!(out, "{}", shell.bottom_bar().join(" · "));
        }
        "poll" => {
            // Опрос слежения за каталогами: без него `watching` — только флаг.
            let changed = shell.poll_dirs();
            let _ = writeln!(out, "{}", if changed { "changed" } else { "same" });
        }
        _ => return None,
    }
    Some(Control::Continue)
}
