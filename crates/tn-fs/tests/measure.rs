//! Замеры `FM-58`: задержка отмены и цена первой выдачи строк — числами, а не памятью.
//!
//! Почему отдельным файлом: замеры тяжёлые (гигабайт, сотни мегабайт), поэтому они за `#[ignore]`
//! и запускаются вручную релизной сборкой. Обычный `cargo test` их не трогает — иначе прогон стал бы
//! медленнее без единого нового ответа.
//!
//! ```bash
//! cargo test -p tn-fs --release --test measure -- --ignored --nocapture
//! ```
//!
//! Порог — «факт плюс половина» (правило карточки) и **не ниже пола**: у десятимиллисекундного
//! замера половина — это шум планировщика, а не бюджет. Пол назван рядом с порогом.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tn_fs::ops::{self, CancelToken, ConflictPolicy};

/// Гигабайт — то, на чём задержку отмены видно: на мелком файле её не отличить от нуля.
const BIG: u64 = 1024 * 1024 * 1024;
/// Порог задержки: факт замера 02.12 — единицы миллисекунд, пол в 50 мс оставлен затем, чтобы
/// загруженная машина не делала тест красным (`GAPS.md` §1к).
const CANCEL_BUDGET: Duration = Duration::from_millis(50);

/// Каталог замера: `CARGO_TARGET_TMPDIR` лежит на том же большом томе, что и сборка. В `/tmp`
/// гигабайт может не поместиться — там tmpfs в памяти (`/tmp` = 992 МБ в песочнице).
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("tn-measure-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("каталог замера");
    dir
}

fn median_of_five(runs: &mut [Duration]) -> Duration {
    runs.sort();
    runs[runs.len() / 2]
}

#[test]
#[ignore = "замер: cargo test -p tn-fs --release --test measure -- --ignored --nocapture"]
fn cancelling_a_gib_copy_stops_within_its_budget() {
    let dir = scratch("cancel");
    let source = dir.join("big.bin");
    // Источник размером 1 ГиБ. Данные пишутся блоками: разметка (sparse) прошла бы копию
    // мгновенно, и отменять было бы нечего.
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&source).expect("файл");
        let block = vec![7u8; 1024 * 1024];
        for _ in 0..(BIG / (1024 * 1024)) {
            file.write_all(&block).expect("запись");
        }
        file.sync_all().expect("сброс");
    }

    let mut runs = Vec::with_capacity(5);
    for attempt in 0..5 {
        let destination = dir.join(format!("copy-{attempt}"));
        std::fs::create_dir_all(&destination).expect("назначение");
        let cancel = CancelToken::new();
        let worker = {
            let cancel = cancel.clone();
            let source = source.clone();
            let destination = destination.clone();
            std::thread::spawn(move || {
                ops::copy(
                    std::slice::from_ref(&source),
                    &destination,
                    ConflictPolicy::Ask,
                    &cancel,
                )
            })
        };
        // Отмена приходит снаружи — как `Ctrl+Break` из интерфейса, а не изнутри копии.
        std::thread::sleep(Duration::from_millis(50));
        let stopped_at = Instant::now();
        cancel.cancel();
        let report = worker.join().expect("поток копии");
        let latency = stopped_at.elapsed();
        // Копия обязана остановиться, а не «доехать»: прогон, где отмена опоздала (файл уже
        // опубликован целиком), про задержку ничего не говорит и в медиану не идёт.
        if report.is_ok() && destination.join("big.bin").exists() {
            let _ = std::fs::remove_dir_all(&destination);
            continue;
        }
        runs.push(latency);
        let _ = std::fs::remove_dir_all(&destination);
    }
    assert!(
        !runs.is_empty(),
        "отмена ни разу не застала копию 1 ГиБ — замер ничего не измерил"
    );
    let count = runs.len();
    let fact = median_of_five(&mut runs);
    println!("отмена копии 1 ГиБ: {fact:?} (прогонов {count}), бюджет {CANCEL_BUDGET:?}");
    assert!(
        fact <= CANCEL_BUDGET,
        "отмена обязана остановить копию на 1 ГиБ, а не «когда-нибудь»: {fact:?} > {CANCEL_BUDGET:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Сколько стоит свёртка: три суммы против одной (`FM-61`, заход 104).
///
/// Дублям нужен только SHA-256, но движок сумм считает три величины одним проходом — и это не
/// бесплатно: MD5 в этой связке самый медленный. Замер отвечает на вопрос числом, а не «SHA быстрый».
///
/// Порог — **отношение**, а не абсолют: на машине без SHA-NI обе величины падают, но отношение
/// «во сколько раз дороже тройной проход» остаётся свойством кода, а не железа.
/// Пол отношения — 1,5×: меньше значило бы «MD5 ничего не стоил», и тогда лишняя работа не оправдана
/// разговором, а оправдана только тем, что суммы нужны меню.
#[test]
#[ignore = "тяжёлый замер: 256 МиБ, релизная сборка (`cargo test -p tn-fs --release --test measure -- --ignored --nocapture`)"]
fn a_single_sha256_costs_less_than_the_triple_sum() {
    const SIZE: u64 = 256 * 1024 * 1024;
    /// Порог отношения: тройной проход обязан быть дороже хотя бы на половину.
    const RATIO_FLOOR: f64 = 1.5;

    let dir = scratch("hash");
    let path = dir.join("payload.bin");
    {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&path).expect("файл замера");
        let chunk = vec![0x5Au8; 1024 * 1024];
        for _ in 0..SIZE / chunk.len() as u64 {
            file.write_all(&chunk).expect("запись");
        }
        file.sync_all().expect("на диск");
    }
    let mb = SIZE as f64 / (1024.0 * 1024.0);

    // По два прохода: первый греет страницы, второй — замер (иначе мерим диск, а не свёртку).
    let _ = tn_fs::digest::checksums(&path).expect("прогрев тройной");
    let start = Instant::now();
    let triple = tn_fs::digest::checksums(&path).expect("тройная свёртка");
    let triple_time = start.elapsed();

    let _ = tn_fs::digest::sha256_with(&path, &CancelToken::new()).expect("прогрев одиночной");
    let start = Instant::now();
    let single = tn_fs::digest::sha256_with(&path, &CancelToken::new()).expect("одиночная свёртка");
    let single_time = start.elapsed();

    let triple_rate = mb / triple_time.as_secs_f64();
    let single_rate = mb / single_time.as_secs_f64();
    let ratio = single_rate / triple_rate;
    println!(
        "свёртка 256 МиБ: три суммы {triple_rate:.0} МБ/с, только SHA-256 {single_rate:.0} МБ/с, \
         отношение {ratio:.2}× (пол {RATIO_FLOOR:.1}×)"
    );
    assert_eq!(single, triple.sha256, "одно содержимое — одна свёртка");
    assert!(
        ratio >= RATIO_FLOOR,
        "одиночная свёртка обязана быть дешевле тройной: {ratio:.2}× < {RATIO_FLOOR:.1}×"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
