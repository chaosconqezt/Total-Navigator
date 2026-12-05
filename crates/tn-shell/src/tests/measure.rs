//! Память при просмотре крупных файлов (`FM-58`, замер 3). Числа — в `docs/GAPS.md` §1к.
//!
//! Замер тяжёлый (пишет 100 МиБ), поэтому он за `#[ignore]`:
//!
//! ```bash
//! cargo test -p tn-shell --release --ignored --nocapture viewing
//! ```
//!
//! Пределы чтения в коде есть (`TEXT_LIMIT` = 8 МиБ), а проверки не было: файл на 100 МиБ обязан
//! стоить столько же памяти, сколько на 8 МиБ, потому что читается начало, а не весь файл.

#![cfg(target_os = "linux")]

use super::*;

/// Сколько стоит **первый** просмотр файла в 8 МиБ: текст в памяти, строки, разбор. Факт замера
/// 02.12 — 27 888 Кб (3,4 предела текста: строки и их границы дороже самого текста), порог — факт
/// плюс половина (правило `FM-58`), округлённый вверх: 42 МиБ.
const FIRST_VIEW_BUDGET_KIB: u64 = 42 * 1024;

/// Сколько **добавляет** файл в 100 МиБ сверх восьмимегабайтного. Факт — 16 320 Кб: это кэш
/// превью и разбор второго файла, а не 92 МиБ разницы, поэтому порог 24 МиБ (факт плюс половина).
/// Число больше нуля намеренно: требовать «ровно столько же» значило бы запретить кэш.
const LARGER_FILE_EXTRA_KIB: u64 = 24 * 1024;

/// Пик памяти процесса, Кб. Именно пик (`VmHWM`), а не текущее значение: память, отданная
/// аллокатору, из `VmRSS` не уходит, и второй такой же просмотр выглядел бы бесплатным. Пик не
/// убывает никогда — поэтому «файл побольше ничего не добавил» видно честно.
/// Linux-only: на других платформах замер не изображается — «не проверено» честнее выдуманного нуля.
#[cfg(target_os = "linux")]
fn peak_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("status");
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let number: String = rest.chars().filter(char::is_ascii_digit).collect();
            return number.parse().expect("VmHWM числом");
        }
    }
    panic!("в /proc/self/status нет VmHWM");
}

/// Файл заданного размера из строк текста: важно, что это **текст**, а не мусор, — иначе просмотр
/// откроет hex-вид и замер станет про другое. Пишется блоками: собирать 100 МиБ одной строкой
/// значило бы поднять пик памяти самим замером и мерить свою же подготовку.
fn text_file(dir: &Path, name: &str, bytes: u64) -> PathBuf {
    use std::io::Write;
    let path = dir.join(name);
    let line = "строка текста для замера памяти в просмотре F3\n";
    let mut block = String::with_capacity(1024 * 1024 + line.len());
    while block.len() < 1024 * 1024 {
        block.push_str(line);
    }
    let mut file = std::fs::File::create(&path).expect("файл замера");
    let mut written = 0;
    while written < bytes {
        let piece = (bytes - written).min(block.len() as u64) as usize;
        file.write_all(&block.as_bytes()[..piece]).expect("запись");
        written += piece as u64;
    }
    file.sync_all().expect("сброс");
    path
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "замер: cargo test -p tn-shell --release --ignored --nocapture viewing"]
fn viewing_a_large_file_costs_no_more_memory_than_the_limit() {
    let dir = work_dir("measure-view-memory");
    let small = text_file(&dir, "small.txt", tn_fs::TEXT_LIMIT);
    let big = text_file(&dir, "big.txt", 100 * 1024 * 1024);

    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    let before = peak_kib();
    assert_eq!(
        shell.open_view_path(&small),
        Outcome::Done,
        "8 МиБ открылись"
    );
    let after_small = peak_kib();
    assert_eq!(
        shell.open_view_path(&big),
        Outcome::Done,
        "100 МиБ открылись"
    );
    let after_big = peak_kib();

    let cost_small = after_small.saturating_sub(before);
    let cost_big = after_big.saturating_sub(after_small);
    // Число печатается всегда: замер без названного числа — дневник, а не отчёт.
    println!(
        "просмотр (пик): 8 МиБ — {cost_small} Кб (порог {FIRST_VIEW_BUDGET_KIB}), \
+100 МиБ — {cost_big} Кб (порог {LARGER_FILE_EXTRA_KIB})"
    );
    assert!(
        cost_small <= FIRST_VIEW_BUDGET_KIB,
        "просмотр файла в 8 МиБ стоит {cost_small} Кб, порог {FIRST_VIEW_BUDGET_KIB} Кб"
    );
    // Главное: размер файла не переезжает в память. Второй файл — на 92 МиБ больше, а стоить
    // обязан не дороже первого: читается начало, предел назван в `state.limits.text`.
    assert!(
        cost_big <= LARGER_FILE_EXTRA_KIB,
        "100 МиБ добавили {cost_big} Кб при разнице в 92 МиБ — размер файла утёк в память"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
