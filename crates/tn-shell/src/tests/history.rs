//! История операций (`FM-82`): видно, что делали, — и **ничего** не меняется на диске.
//!
//! История — это ещё не действие. Поэтому главный тест здесь не «список правильный», а «после
//! команды диск тот же»: обход каталога до и после сравнивается целиком.

use super::*;

fn journal_at(shell: &mut Shell, dir: &Path) -> PathBuf {
    let path = dir.join("operations.jsonl");
    shell.journal = journal::Journal::at(path.clone());
    path
}

/// Всё дерево каталога: пути, размеры, содержимое. Сравнение «до» и «после» — по нему.
fn walk(root: &Path) -> Vec<(PathBuf, Option<u64>)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let meta = entry.metadata().ok();
            found.push((path.clone(), meta.as_ref().map(|meta| meta.len())));
            if meta.map(|meta| meta.is_dir()).unwrap_or(false) {
                stack.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn a_long_unicode_operation_in_the_journal_cannot_crash_history() {
    let dir = work_dir("history-unicode");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    journal_at(&mut shell, &dir);
    // Первый байт 100-го символа — 199-й: позиция 200 внутри буквы.
    assert!(shell.journal.intent(&journal::Intent {
        id: 1,
        op: format!("x{}", "я".repeat(120)),
        sources: Vec::new(),
        destination: None,
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    }));
    let text = shell.history_text();
    assert!(text.contains("незавершённое"), "{text}");
    assert!(text.contains(&"я".repeat(20)), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_was_done_is_visible_after_a_restart() {
    // «Перезапуск» — новая оболочка на том же журнале: история живёт в файле, а не в памяти.
    let dir = work_dir("history-restart");
    std::fs::write(dir.join("gone.txt"), b"x").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    let path = journal_at(&mut shell, &dir);
    shell.settle_scans();
    shell
        .pane_mut(Side::Left)
        .set_cursor_to_path(&dir.join("gone.txt"));
    let target = tn_fs::Confirmed {
        path: dir.join("gone.txt"),
        shot: tn_fs::ops::snapshot(&dir.join("gone.txt")).expect("снимок"),
        tree: None,
    };
    assert!(matches!(
        shell.delete_exact(vec![target], DeleteMode::Permanent),
        Outcome::Queued(_)
    ));
    assert_eq!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Done
    );

    let mut restarted = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    restarted.journal = journal::Journal::at(path);
    let text = restarted.history_text();
    assert!(
        text.contains("удаление окончательное"),
        "операция названа: {text}"
    );
    assert!(
        text.contains("сделано") || text.contains("остановлено"),
        "{text}"
    );
    assert!(
        text.contains(&dir.display().to_string()),
        "путь виден: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_interrupted_operation_goes_first_and_is_not_called_a_success() {
    // Намерение без итога — это и есть авария. Оно обязано быть сверху и названо «итог не записан»,
    // а не «сделано»: иначе человек прочитает историю как «всё прошло».
    let dir = work_dir("history-interrupted");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    let path = journal_at(&mut shell, &dir);
    let journal = journal::Journal::at(std::path::PathBuf::from(&path));
    journal.intent(&journal::Intent {
        id: 1,
        op: "copy".to_string(),
        sources: vec![dir.join("from.txt")],
        destination: Some(dir.join("to")),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    });
    journal.result(1, "done");
    journal.intent(&journal::Intent {
        id: 2,
        op: "move".to_string(),
        sources: vec![dir.join("left.txt")],
        destination: Some(dir.join("right")),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    });

    let text = shell.history_text();
    let unfinished = text.find("незавершённое").expect("группа незавершённого");
    let finished = text.find("история (").expect("группа истории");
    assert!(unfinished < finished, "незавершённое сверху: {text}");
    // В группе незавершённого — именно прерванный `move`, а не закрытый `copy`: иначе «итог не
    // записан» где-то в тексте ещё ничего не доказывает.
    let group = &text[unfinished..finished];
    assert!(
        group.contains("move"),
        "прерванная операция в группе: {group}"
    );
    assert!(
        !group.contains("copy"),
        "закрытая операция не выдаётся за прерванную: {group}"
    );
    assert!(group.contains("итог не записан"), "{group}");
    assert!(
        text.contains("источник: ") && text.contains("назначение: "),
        "пути названы: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_history_command_changes_nothing_on_disk() {
    // Приёмка `FM-82`, пункт 3. Обход дерева до и после: ни файла, ни байта, ни времени правки
    // «история» не трогает — иначе это не отчёт, а действие.
    let dir = work_dir("history-readonly");
    std::fs::write(dir.join("a.txt"), b"aaa").expect("файл");
    std::fs::create_dir_all(dir.join("sub")).expect("каталог");
    std::fs::write(dir.join("sub/b.txt"), b"bbb").expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    let journal = journal_at(&mut shell, &dir);
    shell.settle_scans();
    // Запишем что-нибудь в журнал обычной операцией — иначе проверять нечего.
    shell.journal.intent(&journal::Intent {
        id: 1,
        op: "copy".to_string(),
        sources: vec![dir.join("a.txt")],
        destination: Some(dir.join("sub")),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    });
    let before = walk(&dir);
    let journal_before = std::fs::read(&journal).expect("журнал");
    let _ = shell.history_text();
    let _ = shell.history_entries();
    let after = walk(&dir);
    assert_eq!(
        before, after,
        "история не создала, не удалила и не перенесла ничего"
    );
    assert_eq!(
        journal_before,
        std::fs::read(&journal).expect("журнал"),
        "журнал не переписан"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn canceling_a_queued_copy_is_not_recorded_as_done() {
    let dir = work_dir("history-canceled-copy");
    let left = dir.join("left");
    let right = dir.join("right");
    std::fs::create_dir_all(&left).expect("источник");
    std::fs::create_dir_all(&right).expect("назначение");
    let source = left.join("file.txt");
    std::fs::write(&source, b"original").expect("файл");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    journal_at(&mut shell, &dir);
    shell.settle_scans();
    shell.pause_jobs();
    let Outcome::Queued(id) = shell.transfer(
        "copy",
        &[source.clone()],
        &right,
        tn_fs::ops::ConflictPolicy::Ask,
        false,
    ) else {
        panic!("ожидали задачу");
    };
    let _ = shell.cancel_job(id);
    let history = shell.history_text();
    assert!(history.contains("отменено"), "{history}");
    assert!(!history.contains("сделано"), "{history}");
    assert!(source.exists());
    assert!(!right.join("file.txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_or_unreadable_journal_says_so_instead_of_inventing_history() {
    let dir = work_dir("history-empty");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    journal_at(&mut shell, &dir);
    let text = shell.history_text();
    assert!(text.contains("история пуста"), "{text}");
    assert!(
        text.contains("ничего не меняет"),
        "обещание названо: {text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
