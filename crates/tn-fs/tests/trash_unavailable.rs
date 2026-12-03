//! `FM-56`, дыра 7 и `FM-92`: корзина недоступна. Обещание `FS-SAFETY.md` §7 — окончательное удаление только
//! с отдельным согласием, а не «корзина не вышла, значит снесём».
//!
//! Подменить `XDG_DATA_HOME` в своём процессе нельзя: `std::env::set_var` в этой редакции —
//! `unsafe`, а `unsafe_code` запрещён на уровне workspace. Поэтому сценарий выполняется в **своём
//! процессе**: родитель запускает этот же тест ребёнком с нужным окружением и сверяет диск.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

use tn_fs::ops::{self, CancelToken, DeleteMode};

const SCENARIO: &str = "TN_TRASH_SCENARIO_WORK";

/// Удаление «в корзину», когда корзины нет, — отказ, а файл на месте.
#[test]
fn a_trash_that_cannot_be_reached_refuses_instead_of_deleting_for_good() {
    if let Some(work) = std::env::var_os(SCENARIO) {
        // Мы — ребёнок: здесь корзина уже недоступна (или нет), проверяем и падаем, если не так.
        run_scenario(Path::new(&work));
        return;
    }
    if !cfg!(target_os = "linux") {
        eprintln!("пропуск: подмена XDG_DATA_HOME проверяется на linux (freedesktop-корзина)");
        return;
    }
    let work = std::env::temp_dir().join(format!("tn-trash-unavailable-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("рабочий каталог");
    let doomed = work.join("note.txt");
    fs::write(&doomed, "не удалять окончательно").expect("файл");
    // Вместо каталога данных — обычный файл: создать `<он>/Trash/files` невозможно.
    let blocked = work.join("not-a-dir");
    fs::write(&blocked, "здесь не каталог").expect("файл-ловушка");

    let status = Command::new(std::env::current_exe().expect("путь к тесту"))
        .args([
            "--exact",
            "a_trash_that_cannot_be_reached_refuses_instead_of_deleting_for_good",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(SCENARIO, &work)
        .env("XDG_DATA_HOME", &blocked)
        .env("HOME", &work)
        .status()
        .expect("запуск ребёнка");
    assert!(
        status.success(),
        "в ребёнке сценарий не прошёл: диск или отчёт не те"
    );
    // Родитель сверяет то же самое своими глазами, а не по коду возврата.
    assert!(doomed.exists(), "файл на месте: тихого удаления не было");
    assert_eq!(
        fs::read_to_string(&doomed).unwrap(),
        "не удалять окончательно",
        "содержимое цело"
    );
    assert!(
        !work.join(".local").exists() && !work.join("Trash").exists(),
        "корзина не появилась в подменённом месте"
    );
    let _ = fs::remove_dir_all(&work);
}

fn run_scenario(work: &Path) {
    let doomed = work.join("note.txt");
    let outcome = ops::remove(
        std::slice::from_ref(&doomed),
        DeleteMode::Trash,
        &CancelToken::new(),
    );
    // Никакого «корзина не вышла — снесём»: отказ назван, файл на месте.
    let error = outcome.expect_err("корзины нет, окончательного удаления нет");
    assert_eq!(error.code(), "trash-unavailable", "{error:?}");
    assert!(error.wire().contains("не создать"), "{error:?}");
    assert!(doomed.exists(), "файл на месте после отказа");
}
