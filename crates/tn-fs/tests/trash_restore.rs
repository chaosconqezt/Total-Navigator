//! `FM-77`, `FM-92`: вернуть файл из корзины — отдельное действие, без файловой отмены.
//!
//! Корзина — системная и общая на всю машину. Поэтому сценарий целиком выполняется в **своём
//! процессе** с подменёнными `HOME`/`XDG_DATA_HOME`: тест не трогает настоящую корзину человека и не
//! зависит от того, что в ней уже лежит. Родитель запускает этот же тест ребёнком и потом сверяет
//! диск своими глазами, а не по коду возврата (образец — `trash_unavailable.rs`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

use tn_fs::ops::{CancelToken, Control, OpState};
use tn_fs::trashcan::{self, RestoreProblem};

const SCENARIO: &str = "TN_TRASH_RESTORE_WORK";

/// Отмена после N проверок — как в тестах движка.
struct CancelAfter {
    checks: std::sync::atomic::AtomicUsize,
    limit: usize,
}

impl Control for CancelAfter {
    fn is_cancelled(&self) -> bool {
        self.checks
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            >= self.limit
    }

    fn add_bytes(&self, _bytes: u64) {}
}

#[test]
fn trash_restore_returns_the_file_and_never_overwrites() {
    if let Some(work) = std::env::var_os(SCENARIO) {
        run_scenario(Path::new(&work));
        return;
    }
    if !cfg!(target_os = "linux") {
        eprintln!("пропуск: сценарий корзины проверяется на linux (freedesktop)");
        return;
    }
    let work = std::env::temp_dir().join(format!("tn-trash-restore-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(work.join("data")).expect("каталог данных");
    fs::create_dir_all(work.join("home")).expect("домашний каталог");

    let status = Command::new(std::env::current_exe().expect("путь к тесту"))
        .args([
            "--exact",
            "trash_restore_returns_the_file_and_never_overwrites",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(SCENARIO, &work)
        // Своя корзина: `XDG_DATA_HOME/Trash` — больше нигде ничего не пишется.
        .env("XDG_DATA_HOME", work.join("data"))
        .env("HOME", work.join("home"))
        .status()
        .expect("запуск ребёнка");
    assert!(status.success(), "в ребёнке сценарий не прошёл");
    let _ = fs::remove_dir_all(&work);
}

fn run_scenario(work: &Path) {
    let idle = CancelToken::new();
    let file = work.join("note.txt");
    fs::write(&file, "вернуть меня").expect("файл");

    // Записи создаёт только тестовая системная корзина в изолированном дочернем процессе.
    trash::delete(&file).expect("подготовить запись в тестовой корзине");
    assert!(!file.exists());

    let items = trashcan::list().expect("список корзины читается");
    let found = items
        .iter()
        .find(|item| item.original == file)
        .unwrap_or_else(|| panic!("в корзине нет {}: {items:?}", file.display()));
    assert_eq!(found.name(), "note.txt");
    assert!(found.deleted_at > 0, "время удаления известно: {found:?}");

    // 2. Свободное место — файл возвращается, и записи в корзине больше нет.
    let back = trashcan::restore(std::slice::from_ref(&file), &idle).expect("отчёт");
    assert_eq!(back.restored, vec![file.clone()], "{back:?}");
    assert_eq!(back.state(), OpState::Done);
    assert_eq!(fs::read_to_string(&file).unwrap(), "вернуть меня");
    assert!(
        trashcan::list().unwrap().iter().all(|item| item.original != file),
        "лишней строки в корзине не осталось"
    );

    // 3. Неизвестный путь — не ошибка, а честное «в корзине такого нет».
    let missing = work.join("missing.txt");
    let again = trashcan::restore(std::slice::from_ref(&missing), &idle).expect("отчёт");
    assert_eq!(again.failed[0].problem, RestoreProblem::Missing);
    assert_eq!(again.state(), OpState::Failed);

    // 4. Место занято — отказ, и чужой файл цел: «вернуть» не значит «затереть».
    let other = work.join("report.txt");
    fs::write(&other, "удалённая версия").expect("файл");
    trash::delete(&other).expect("тестовая корзина");
    fs::write(&other, "новая версия").expect("новый файл на том же месте");
    let busy = trashcan::restore(std::slice::from_ref(&other), &idle).expect("отчёт");
    assert!(busy.restored.is_empty(), "{busy:?}");
    assert_eq!(busy.failed[0].problem, RestoreProblem::Occupied);
    assert_eq!(
        fs::read_to_string(&other).unwrap(),
        "новая версия",
        "чужой файл не тронут — замены не было"
    );
    assert!(
        trashcan::list().unwrap().iter().any(|item| item.original == other),
        "запись осталась в корзине: отказ ничего не снял"
    );

    // 4б. С этим путём в корзине оказались **две** записи: какую вернуть — не угадываем.
    let twice = work.join("twice.txt");
    for version in ["первая", "вторая"] {
        fs::write(&twice, version).expect("файл");
        trash::delete(&twice).expect("тестовая корзина");
    }
    let twins = trashcan::restore(std::slice::from_ref(&twice), &idle).expect("отчёт");
    assert!(twins.restored.is_empty(), "ни одну не вернули наугад: {twins:?}");
    assert_eq!(twins.failed[0].problem, RestoreProblem::Twice);
    assert!(!twice.exists(), "на месте ничего не появилось");

    // 5. Отмена посреди: первая вернулась, до второй не дошли — и это сказано.
    let mut pair = Vec::new();
    for name in ["first.txt", "second.txt"] {
        let path = work.join(name);
        fs::write(&path, name).expect("файл");
        trash::delete(&path).expect("тестовая корзина");
        pair.push(path);
    }
    let stop = CancelAfter {
        checks: std::sync::atomic::AtomicUsize::new(0),
        limit: 1,
    };
    let stopped = trashcan::restore(&pair, &stop).expect("отчёт");
    assert!(stopped.canceled, "отмена названа: {stopped:?}");
    assert_eq!(stopped.restored, vec![pair[0].clone()], "{stopped:?}");
    assert_eq!(stopped.left, vec![pair[1].clone()], "до второго не дошли и сказали это");
    assert!(pair[0].exists() && !pair[1].exists(), "{stopped:?}");
    assert_eq!(stopped.state(), OpState::Partial, "часть вернулась — это «частично»");
}
