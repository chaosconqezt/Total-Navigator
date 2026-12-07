//! Восстановление после аварийного завершения: журнал, отчёт, явные действия.
//!
//! Проверки держатся за одно правило: журнал — **отчёт**, а не обещание отмены. Поэтому здесь
//! нет теста «операция вернулась»; есть тесты «видно, что началось», «вернуть нельзя — так и
//! сказано» и «временные файлы убираются только по явному ответу».

use super::*;

/// Журнал в каталоге теста: прогон не имеет права писать в настоящий конфиг человека.
fn journal_at(shell: &mut Shell, dir: &Path) -> PathBuf {
    let path = dir.join("operations.jsonl");
    shell.journal = journal::Journal::at(path.clone());
    path
}

/// Строки журнала: по одной записи JSONL.
fn lines(path: &Path) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// Разрезание через форму (`ask_split` → поле → принятие): постановка в очередь и запись
/// в журнале те же, что у любой двери разрезания.
fn split_via_dialog(shell: &mut Shell, size: &str) -> Outcome {
    assert!(matches!(shell.ask_split(), Outcome::Question(_)));
    shell.dialog_select_all();
    shell.dialog_type(size);
    shell.dialog_choose(Choice::Ok)
}

#[test]
fn an_unreadable_journal_is_not_reported_as_empty() {
    let dir = work_dir("recovery-unreadable");
    let path = dir.join("operations.jsonl");
    // Чтение каталога как файла отказывает и при запуске теста от root.
    std::fs::create_dir(&path).expect("каталог вместо журнала");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path.clone());
    let text = shell.recovery_text();
    assert!(text.contains("не удалось прочитать журнал"), "{text}");
    assert!(!text.contains("незавершённых операций нет"), "{text}");
    let state = shell.recovery_json();
    assert!(state["error"].as_str().is_some(), "{state}");
    assert!(state["count"].is_null(), "{state}");
    assert!(shell.history_text().contains("не удалось прочитать журнал"));
    assert!(
        matches!(shell.recovery_clean(), Outcome::Error(message) if message.contains("не удалось прочитать"))
    );
    assert!(
        matches!(shell.recovery_restore(), Outcome::Error(message) if message.contains("не удалось прочитать"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_intent_does_not_close_an_older_operation_with_the_same_id() {
    let dir = work_dir("recovery-failed-intent");
    let path = dir.join("operations.jsonl");
    std::fs::create_dir(&path).expect("непишущийся журнал");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path.clone());
    let id = shell.journal_intent("copy", &[dir.join("new")], None, false);
    assert!(id.is_none(), "отказ записи не создаёт связь с итогом");
    assert!(
        shell
            .recovery_text()
            .contains("не удалось прочитать журнал")
    );
    std::fs::remove_dir(&path).expect("восстановить доступ");
    let journal = journal::Journal::at(path);
    assert!(journal.intent(&journal::Intent {
        id: 1,
        op: "move".to_string(),
        sources: vec![dir.join("old")],
        destination: None,
        trash: false,
        at: journal::now(),
        pid: 123,
        token: journal::Token::Legacy,
    }));
    shell.journal_result(id, "done");
    shell.link_journal(42, id);
    shell.close_journal_of_job(42, "done");
    let open = journal.interrupted().expect("журнал читается");
    assert_eq!(open.len(), 1, "старое намерение не закрыто чужим итогом");
    assert_eq!(open[0].intent.sources, vec![dir.join("old")]);
    assert!(
        shell
            .recovery_text()
            .contains("сведения об операциях могут быть неполными")
    );
    assert!(shell.recovery_json()["warning"].as_str().is_some());
    assert!(
        shell
            .history_text()
            .contains("сведения об операциях могут быть неполными")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_failed_result_write_leaves_a_warning_after_the_journal_becomes_readable_again() {
    let dir = work_dir("recovery-failed-result");
    let path = dir.join("operations.jsonl");
    let saved = dir.join("saved-journal");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path.clone());
    let id = shell.journal_intent("move", &[dir.join("source")], None, false);
    assert!(id.is_some());
    std::fs::rename(&path, &saved).expect("временно убрать журнал");
    std::fs::create_dir(&path).expect("сбой записи");
    shell.journal_result(id, "done");
    std::fs::remove_dir(&path).expect("убрать причину сбоя");
    std::fs::rename(&saved, &path).expect("вернуть журнал");
    let items = shell.recovery_items().expect("журнал читается");
    assert_eq!(
        items.len(),
        1,
        "намерение осталось без подтверждённого итога"
    );
    assert!(
        shell
            .recovery_text()
            .contains("сведения об операциях могут быть неполными")
    );
    assert!(shell.recovery_json()["warning"].as_str().is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_operation_after_a_torn_journal_tail_remains_visible() {
    use std::io::Write;
    let dir = work_dir("recovery-after-torn-tail");
    let path = dir.join("operations.jsonl");
    let journal = journal::Journal::at(path.clone());
    assert!(journal.intent(&journal::Intent {
        id: 77,
        op: "copy".to_string(),
        sources: vec![dir.join("old")],
        destination: None,
        trash: false,
        at: journal::now(),
        pid: 123,
        token: journal::Token::Legacy,
    }));
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("журнал");
    file.write_all(b"{\"kind\":\"result\",\"id\":77,\"sta")
        .expect("обрывок");
    drop(file);
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path);
    let id = shell.journal_intent("move", &[dir.join("new")], None, false);
    assert!(id.is_some());
    let items = shell.recovery_items().expect("журнал");
    assert_eq!(items.len(), 2, "оба намерения видны после обрыва");
    assert!(
        items
            .iter()
            .any(|(item, _)| item.intent.sources == vec![dir.join("new")])
    );
    shell.journal_result(id, "done");
    let items = shell.recovery_items().expect("журнал");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].0.intent.sources, vec![dir.join("old")]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn damaged_journal_is_visible_and_cannot_be_dismissed_as_complete() {
    let dir = work_dir("recovery-damaged-warning");
    let path = dir.join("operations.jsonl");
    let journal = journal::Journal::at(path.clone());
    let item = journal::Intent {
        id: 94,
        op: "copy".to_string(),
        sources: vec![dir.join("source")],
        destination: None,
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    };
    assert!(journal.intent(&item));
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    file.write_all(b"{broken\n").unwrap();
    drop(file);
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    shell.journal = journal::Journal::at(path.clone());
    assert!(
        shell
            .recovery_text()
            .contains("повреждённых строк журнала: 1")
    );
    assert!(
        shell
            .history_text()
            .contains("повреждённых строк журнала: 1")
    );
    assert!(shell.recovery_json()["warning"].as_str().is_some());
    assert!(matches!(
        shell.recovery_dismiss(item.id, item.pid, item.at),
        Outcome::Question(_)
    ));
    assert_eq!(
        shell.dialog_choose(Choice::Yes),
        Outcome::Error("recovery-journal-corrupt".to_string())
    );
    assert_eq!(journal.interrupted().unwrap().len(), 1);
    std::fs::write(&path, b"{broken\n").unwrap();
    assert!(shell.recovery_text().contains("повреждённых строк"));
    assert!(!shell.history_text().contains("история пуста"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn queued_split_does_not_use_a_replacement() {
    let dir = work_dir("queued-split-replaced");
    let source = dir.join("source.bin");
    std::fs::write(&source, b"chosen").unwrap();
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    let journal_path = journal_at(&mut shell, &dir);
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&source);
    shell.pause_jobs();
    assert!(matches!(split_via_dialog(&mut shell, "2"), Outcome::Queued(_)));
    std::fs::rename(&source, dir.join("saved")).unwrap();
    std::fs::write(&source, b"foreign replacement").unwrap();
    shell.resume_jobs();
    shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(!tn_fs::split::part_path(&source, 1).exists());
    assert_eq!(std::fs::read(&source).unwrap(), b"foreign replacement");
    let entries = lines(&journal_path);
    assert_eq!(entries[1]["state"], "failed");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn split_and_join_journal_the_actual_outcome() {
    let dir = work_dir("journal-split-join");
    let source = dir.join("file.bin");
    std::fs::write(&source, b"abcd").unwrap();
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    let journal_path = journal_at(&mut shell, &dir);
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&source);
    // Занятая часть заставляет движок отказать до записи: журнал не должен назвать это done.
    let first = tn_fs::split::part_path(&source, 1);
    std::fs::write(&first, b"foreign").unwrap();
    assert!(matches!(split_via_dialog(&mut shell, "2"), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let entries = lines(&journal_path);
    assert_eq!(entries[0]["op"], "split");
    assert_eq!(entries[1]["state"], "failed");
    assert_eq!(std::fs::read(&first).unwrap(), b"foreign");
    std::fs::remove_file(&first).unwrap();
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&source);
    assert!(matches!(split_via_dialog(&mut shell, "2"), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let entries = lines(&journal_path);
    assert_eq!(entries[2]["op"], "split");
    assert_eq!(entries[3]["state"], "done");
    // Для join итог уже занят исходником: отказ тоже обязан быть в журнале.
    shell.refresh_both();
    shell.settle_scans();
    shell.pane_mut(Side::Left).set_cursor_to_path(&first);
    // Сборка теперь спрашивает (называет собранный файл), задача — по «да».
    assert!(matches!(shell.join_parts_here(), Outcome::Question(_)));
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    shell.wait_jobs(std::time::Duration::from_secs(30));
    let entries = lines(&journal_path);
    assert_eq!(entries[4]["op"], "join");
    assert_eq!(entries[5]["state"], "failed");
    assert_eq!(std::fs::read(&source).unwrap(), b"abcd");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn separate_shells_write_matching_tokens_and_do_not_close_each_other() {
    let dir = work_dir("recovery-two-sessions");
    let path = dir.join("operations.jsonl");
    let mut first = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    let mut second = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    first.journal = journal::Journal::at(path.clone());
    second.journal = journal::Journal::at(path.clone());
    let one = first.journal_intent("copy", &[dir.join("a")], None, false);
    let two = second.journal_intent("move", &[dir.join("b")], None, false);
    assert!(one.is_some() && two.is_some());
    first.journal_result(one, "done");
    let entries = lines(&path);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["token"], entries[2]["token"]);
    assert_ne!(entries[0]["token"], entries[1]["token"]);
    let open = first.recovery_items().expect("журнал");
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].0.intent.sources, vec![dir.join("b")]);
    second.journal_result(two, "done");
    assert!(first.recovery_items().expect("журнал").is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn partial_delete_is_recorded_as_partial_not_failed() {
    let dir = work_dir("journal-partial-delete");
    let first = dir.join("first.txt");
    let second = dir.join("second.txt");
    std::fs::write(&first, b"one").unwrap();
    std::fs::write(&second, b"two").unwrap();
    let targets = vec![
        tn_fs::ops::confirm(&first).unwrap(),
        tn_fs::ops::confirm(&second).unwrap(),
    ];
    std::fs::write(&second, b"a different and longer file").unwrap();
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    let journal_path = journal_at(&mut shell, &dir);
    let queued = shell.delete_exact(targets, DeleteMode::Permanent);
    assert!(matches!(queued, Outcome::Queued(_)));
    let outcome = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(matches!(outcome, Outcome::Error(_)));
    assert!(!first.exists());
    assert_eq!(
        std::fs::read(&second).unwrap(),
        b"a different and longer file"
    );
    let last = shell.last_op.as_ref().expect("частичный отчёт");
    assert_eq!(last.report.state(), tn_fs::OpState::Partial);
    assert_eq!(last.report.removed, vec![first]);
    let entries = lines(&journal_path);
    assert_eq!(entries[1]["state"], "partial");
    assert!(shell.state_json().contains("\"state\":\"partial\""));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn uncertain_delete_is_visible_in_state_even_with_zero_completed_items() {
    let dir = work_dir("uncertain-delete-state");
    let path = dir.join("tree");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    let report = OpReport {
        error: Some(tn_fs::FsError::Io {
            path: Some(path.clone()),
            message: "ошибка удаления".to_string(),
        }),
        possibly_changed: vec![path.clone()],
        ..OpReport::default()
    };
    let outcome = shell.finish_operation("delete", |_| Ok(report));
    assert!(
        matches!(outcome, Outcome::Error(ref message) if message.contains("результат изменения неизвестен"))
    );
    let state = shell.state_json();
    assert!(state.contains("\"state\":\"partial\""), "{state}");
    assert!(state.contains("\"possibly_changed\":"), "{state}");
    // В JSON обратные слэши пути экранированы; сравниваем с тем, что реально в строке.
    let escaped = path.display().to_string().replace('\\', "\\\\");
    assert!(state.contains(&escaped), "{state}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failed_delete_does_not_reuse_an_old_partial_report_in_the_journal() {
    let dir = work_dir("journal-old-report");
    let path = dir.join("file");
    std::fs::write(&path, b"old").unwrap();
    let target = tn_fs::ops::confirm(&path).unwrap();
    std::fs::write(&path, b"different and longer").unwrap();
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    let journal_path = journal_at(&mut shell, &dir);
    shell.remember_op(
        "old",
        OpReport {
            files: 1,
            canceled: true,
            ..Default::default()
        },
    );
    assert!(matches!(
        shell.delete_exact(vec![target], DeleteMode::Permanent),
        Outcome::Queued(_)
    ));
    assert!(matches!(
        shell.wait_jobs(std::time::Duration::from_secs(30)),
        Outcome::Error(_)
    ));
    assert_eq!(lines(&journal_path)[1]["state"], "failed");
    assert_eq!(std::fs::read(path).unwrap(), b"different and longer");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_delete_writes_its_intent_and_its_result() {
    let dir = work_dir("recovery-delete");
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
    let queued = shell.delete_exact(vec![target], DeleteMode::Permanent);
    assert!(matches!(queued, Outcome::Queued(_)), "{queued:?}");
    let outcome = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(outcome, Outcome::Done, "{outcome:?}");
    assert!(!dir.join("gone.txt").exists(), "файл удалён");

    let entries = lines(&path);
    // Две записи и только они: намерение до работы, итог после. Ничего лишнего, что пришлось бы
    // разбирать при старте.
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(entries[0]["kind"], "intent");
    assert_eq!(entries[0]["op"], "delete");
    assert_eq!(entries[0]["trash"], false);
    assert_eq!(entries[1]["kind"], "result");
    assert_eq!(entries[1]["id"], entries[0]["id"]);
    assert_eq!(entries[1]["state"], "done");
    assert!(
        shell.recovery_items().expect("чтение журнала").is_empty(),
        "закрытая операция после перезапуска не всплывает"
    );
}

#[test]
fn an_interrupted_operation_is_reported_with_paths_and_time() {
    let dir = work_dir("recovery-interrupted");
    let source = dir.join("half.bin");
    std::fs::write(&source, b"x").expect("файл");
    let path = dir.join("operations.jsonl");
    // Намерение без итога — так выглядит журнал после падения машины.
    let journal = journal::Journal::at(path.clone());
    let entry = journal::Intent {
        id: 7,
        op: "copy".to_string(),
        sources: vec![source.clone()],
        destination: Some(dir.clone()),
        trash: false,
        at: journal::now(),
        pid: 4242,
        token: journal::Token::Legacy,
    };
    assert!(journal.intent(&entry), "запись сделана");

    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path.clone());
    let items = shell.recovery_items().expect("чтение журнала");
    assert_eq!(items.len(), 1, "одно незавершённое намерение");
    assert_eq!(items[0].0.intent.op, "copy");
    // Источник на месте — это видно в отчёте числом, а не догадкой.
    assert_eq!(items[0].1.sources_total, 1);
    assert_eq!(items[0].1.sources_left, 1);
    assert!(items[0].1.destination_exists);

    let text = shell.recovery_text();
    assert!(text.contains("copy"), "{text}");
    assert!(text.contains("журнал: "), "{text}");
    assert!(text.contains("отчёт, а не обещание отмены"), "{text}");
}

#[test]
fn state_shows_the_report_until_it_is_resolved() {
    let dir = work_dir("recovery-state");
    let path = dir.join("operations.jsonl");
    let journal = journal::Journal::at(path.clone());
    journal.intent(&journal::Intent {
        id: 1,
        op: "move".to_string(),
        sources: vec![dir.join("missing.txt")],
        destination: Some(dir.clone()),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    });

    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path.clone());
    let state = shell.state_json();
    assert!(state.contains("\"recovery\":{\"count\":1"), "{state}");
    assert!(state.contains("\"sources_left\":0"), "{state}");

    // Пустой журнал — пустой блок: вилка C, `null` вместо `{"count":0}`.
    let empty = work_dir("recovery-state-empty");
    let mut clean = Shell::with_scans(&empty, &empty, ScanPool::default()).expect("оболочка");
    clean.journal = journal::Journal::at(empty.join("operations.jsonl"));
    let state = clean.state_json();
    assert!(state.contains("\"recovery\":null"), "{state}");
}

#[test]
fn restore_refuses_instead_of_pretending() {
    let dir = work_dir("recovery-restore");
    let path = dir.join("operations.jsonl");
    journal::Journal::at(path.clone()).intent(&journal::Intent {
        id: 3,
        op: "copy".to_string(),
        sources: vec![dir.join("a.bin")],
        destination: Some(dir.clone()),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    });
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path);

    match shell.recovery_restore() {
        Outcome::Error(message) => {
            assert!(message.starts_with("restore-impossible:"), "{message}");
            assert!(message.contains("copy"), "названо, о чём речь: {message}");
        }
        other => panic!("восстановление обязано отказать, а не обещать: {other:?}"),
    }
    // Отказ ничего не закрыл: намерение по-прежнему в отчёте.
    assert_eq!(shell.recovery_items().expect("чтение журнала").len(), 1);
}

#[cfg(unix)]
#[test]
fn recovery_counts_dangling_symlinks_and_does_not_call_errors_missing() {
    let dir = work_dir("recovery-presence");
    let journal_path = dir.join("operations.jsonl");
    let dangling = dir.join("link");
    std::os::unix::fs::symlink(dir.join("missing"), &dangling).unwrap();
    let not_dir = dir.join("not-a-directory");
    std::fs::write(&not_dir, b"file").unwrap();
    let unknown = not_dir.join("child");
    let journal = journal::Journal::at(journal_path.clone());
    assert!(journal.intent(&journal::Intent {
        id: 1,
        op: "move".into(),
        sources: vec![dangling.clone(), unknown.clone()],
        destination: Some(unknown),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    }));
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    shell.journal = journal::Journal::at(journal_path);
    let items = shell.recovery_items().unwrap();
    assert_eq!(items[0].1.sources_left, 1);
    assert_eq!(items[0].1.sources_unknown, 1);
    assert!(!items[0].1.destination_exists);
    assert!(items[0].1.destination_unknown);
    let state = shell.state_json();
    assert!(state.contains("\"sources_unknown\":1"), "{state}");
    assert!(state.contains("\"destination_unknown\":true"), "{state}");
    let text = shell.recovery_text();
    assert!(text.contains("идентичность не проверена"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn clean_parts_asks_defaults_to_cancel_and_refuses_a_replaced_file() {
    let dir = work_dir("panel-clean-race");
    let part = dir.join(".tn-part-original");
    let old = dir.join("saved-original");
    std::fs::write(&part, b"old").unwrap();
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    assert!(matches!(shell.clean_parts(), Outcome::Question(_)));
    let dialog = shell.dialog().unwrap();
    assert!(dialog.prompt.contains(".tn-part-original"));
    assert_eq!(dialog.selected_choice(), Some(Choice::Cancel));
    assert_eq!(shell.dialog_accept(), Outcome::Done);
    assert_eq!(std::fs::read(&part).unwrap(), b"old");
    assert!(shell.recovery_pending_parts.is_empty());

    assert!(matches!(shell.clean_parts(), Outcome::Question(_)));
    std::fs::rename(&part, &old).unwrap();
    std::fs::write(&part, b"different data").unwrap();
    assert!(
        matches!(shell.dialog_choose(Choice::Yes), Outcome::Error(ref text) if text.contains("element-changed"))
    );
    assert_eq!(std::fs::read(&part).unwrap(), b"different data");
    assert_eq!(std::fs::read(&old).unwrap(), b"old");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn clean_parts_refuses_a_list_too_long_to_confirm() {
    let dir = work_dir("panel-clean-too-many");
    for i in 0..6 {
        std::fs::write(dir.join(format!(".tn-part-{i}")), b"data").unwrap();
    }
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    assert!(
        matches!(shell.clean_parts(), Outcome::Error(ref text) if text.starts_with("too-many-parts:"))
    );
    assert!(shell.dialog().is_none());
    for i in 0..6 {
        assert_eq!(
            std::fs::read(dir.join(format!(".tn-part-{i}"))).unwrap(),
            b"data"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn another_open_dialog_cannot_be_replaced_by_clean_parts() {
    let dir = work_dir("panel-clean-dialog");
    let part = dir.join(".tn-part-file");
    std::fs::write(&part, b"important").unwrap();
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    assert!(matches!(shell.clean_parts(), Outcome::Question(_)));
    let original = shell.dialog().unwrap().prompt.clone();
    assert_eq!(
        shell.clean_parts(),
        Outcome::Error("dialog-already-open".into())
    );
    assert_eq!(shell.dialog().unwrap().prompt, original);
    // Части ждут ответа в слоте диалога: staging-поле забрал `dialog_open`.
    assert!(
        matches!(
            shell.dialogs.last().map(|slot| &slot.pending),
            Some(PendingAction::RecoveryParts(parts)) if parts.len() == 1
        ),
        "части на месте в слоте диалога"
    );
    assert_eq!(shell.dialog_choose(Choice::No), Outcome::Done);
    assert_eq!(std::fs::read(&part).unwrap(), b"important");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn clean_parts_refuses_symlinks() {
    let dir = work_dir("panel-clean-symlink");
    let target = dir.join("valuable");
    std::fs::write(&target, b"keep").unwrap();
    let link = dir.join(".tn-part-link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).unwrap();
    assert!(
        matches!(shell.clean_parts(), Outcome::Error(ref text) if text.starts_with("recovery-not-a-file:"))
    );
    assert!(
        std::fs::symlink_metadata(link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(target).unwrap(), b"keep");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn cleaning_parts_asks_first_and_removes_only_after_yes() {
    let dir = work_dir("recovery-clean");
    let part = dir.join(".tn-part-77");
    std::fs::write(&part, b"half").expect("остаток");
    let path = dir.join("operations.jsonl");
    journal::Journal::at(path.clone()).intent(&journal::Intent {
        id: 9,
        op: "copy".to_string(),
        sources: vec![dir.join("half.bin")],
        destination: Some(dir.clone()),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    });
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path.clone());

    let asked = shell.recovery_clean();
    assert!(matches!(asked, Outcome::Question(_)), "{asked:?}");
    // Вид вопроса виден в `state` — по нему агент понимает, о чём спрашивают.
    assert!(shell.state_json().contains("\"confirm-recovery-clean\""));
    assert!(part.exists(), "до ответа ничего не удалено");

    let done = shell.dialog_choose(Choice::Yes);
    assert_eq!(done, Outcome::Done, "{done:?}");
    assert!(!part.exists(), "временный файл убран по «да»");
    // Уборка остатка не доказывает, что исходная операция завершилась.
    assert_eq!(shell.recovery_items().expect("чтение журнала").len(), 1);
    let entries = lines(&path);
    assert_eq!(entries.len(), 1, "не выдумываем итог прерванной операции");
}

#[test]
fn recovery_cleanup_refuses_a_part_replaced_after_the_question() {
    let dir = work_dir("recovery-part-replaced");
    let part = dir.join(".tn-part-77");
    let old = dir.join("old-part");
    std::fs::write(&part, b"old").expect("остаток");
    let path = dir.join("operations.jsonl");
    journal::Journal::at(path.clone()).intent(&journal::Intent {
        id: 9,
        op: "copy".to_string(),
        sources: vec![dir.join("source")],
        destination: Some(dir.clone()),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    });
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path);
    assert!(matches!(shell.recovery_clean(), Outcome::Question(_)));
    std::fs::rename(&part, &old).expect("прежний остаток");
    std::fs::write(&part, b"new").expect("другой файл");
    let answer = shell.dialog_choose(Choice::Yes);
    assert!(
        matches!(answer, Outcome::Error(ref message) if message.contains("element-changed")),
        "{answer:?}"
    );
    assert_eq!(std::fs::read(&part).expect("новый файл"), b"new");
    assert_eq!(shell.recovery_items().expect("чтение журнала").len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dismiss_requires_confirmation_preserves_files_and_survives_restart() {
    let dir = work_dir("recovery-dismiss");
    let source = dir.join("source");
    let part = dir.join(".tn-part-77");
    std::fs::write(&source, b"source").expect("источник");
    std::fs::write(&part, b"part").expect("остаток");
    let path = dir.join("operations.jsonl");
    let item = journal::Intent {
        id: 91,
        op: "move".to_string(),
        sources: vec![source.clone()],
        destination: Some(dir.clone()),
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    };
    assert!(journal::Journal::at(path.clone()).intent(&item));
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path.clone());
    assert!(
        shell
            .recovery_text()
            .contains(&format!("id 91 pid 1 at {}", item.at))
    );
    assert!(matches!(
        shell.recovery_dismiss(item.id, item.pid, item.at),
        Outcome::Question(_)
    ));
    assert_eq!(
        shell.dialog().and_then(Dialog::selected_choice),
        Some(Choice::Cancel)
    );
    assert!(
        shell
            .dialog()
            .expect("вопрос")
            .prompt
            .contains("Другой процесс может ещё работать")
    );
    assert_eq!(
        shell.recovery_dismiss(item.id, item.pid, item.at),
        Outcome::Error("dialog-already-open".to_string())
    );
    assert_eq!(
        shell.dialog_accept(),
        Outcome::Done,
        "Enter по умолчанию отменяет"
    );
    assert_eq!(shell.recovery_items().expect("журнал").len(), 1);
    assert!(matches!(
        shell.recovery_dismiss(item.id, item.pid, item.at),
        Outcome::Question(_)
    ));
    assert_eq!(shell.dialog_choose(Choice::No), Outcome::Done);
    assert_eq!(shell.recovery_items().expect("журнал").len(), 1);
    assert!(matches!(
        shell.recovery_dismiss(item.id, item.pid, item.at),
        Outcome::Question(_)
    ));
    assert_eq!(shell.dialog_choose(Choice::Yes), Outcome::Done);
    assert!(shell.recovery_items().expect("журнал").is_empty());
    assert!(
        shell
            .recovery_text()
            .contains("скрытые записи остаются в истории")
    );
    assert_eq!(std::fs::read(source).expect("источник"), b"source");
    assert_eq!(std::fs::read(part).expect("остаток"), b"part");
    assert!(
        shell
            .history_text()
            .contains("скрыто человеком; исход неизвестен")
    );
    let mut restarted = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    restarted.journal = journal::Journal::at(path);
    assert!(restarted.recovery_items().expect("журнал").is_empty());
    assert!(
        restarted
            .history_text()
            .contains("скрыто человеком; исход неизвестен")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dismiss_rechecks_the_selected_intent_after_the_question() {
    let dir = work_dir("recovery-dismiss-stale");
    let path = dir.join("operations.jsonl");
    let journal = journal::Journal::at(path.clone());
    let item = journal::Intent {
        id: 92,
        op: "copy".to_string(),
        sources: vec![dir.join("source")],
        destination: None,
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    };
    assert!(journal.intent(&item));
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path);
    assert!(matches!(
        shell.recovery_dismiss(item.id, item.pid, item.at),
        Outcome::Question(_)
    ));
    assert!(journal.result(item.id, "done"));
    assert_eq!(
        shell.dialog_choose(Choice::Yes),
        Outcome::Error("recovery-changed".to_string())
    );
    assert!(!shell.history_text().contains("скрыто человеком"));
    assert!(shell.history_text().contains("сделано"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn dismiss_refuses_a_current_process_or_an_ambiguous_selector() {
    let dir = work_dir("recovery-dismiss-ambiguous");
    let path = dir.join("operations.jsonl");
    let journal = journal::Journal::at(path.clone());
    let item = journal::Intent {
        id: 93,
        op: "copy".to_string(),
        sources: vec![dir.join("a")],
        destination: None,
        trash: false,
        at: journal::now(),
        pid: 1,
        token: journal::Token::Legacy,
    };
    let mut other = item.clone();
    other.sources = vec![dir.join("b")];
    let mut current = item.clone();
    current.id = 94;
    current.pid = std::process::id();
    assert!(journal.intent(&item));
    assert!(journal.intent(&other));
    assert!(journal.intent(&current));
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.journal = journal::Journal::at(path);
    assert_eq!(
        shell.recovery_dismiss(item.id, item.pid, item.at),
        Outcome::Error("recovery-ambiguous".to_string())
    );
    assert_eq!(
        shell.recovery_dismiss(current.id, current.pid, current.at),
        Outcome::Error("recovery-current-process".to_string())
    );
    assert_eq!(shell.recovery_items().expect("журнал").len(), 3);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_queued_copy_is_closed_when_its_job_finishes() {
    let left = work_dir("recovery-copy-left");
    let right = work_dir("recovery-copy-right");
    std::fs::write(left.join("a.txt"), b"aaa").expect("файл");
    let mut shell = Shell::with_scans(&left, &right, ScanPool::default()).expect("оболочка");
    let path = journal_at(&mut shell, &left);
    shell.settle_scans();
    shell.dispatch(Command::MarkFiles);
    assert!(matches!(
        shell.dispatch(Command::Copy),
        Outcome::Question(_)
    ));
    assert!(matches!(shell.dialog_accept(), Outcome::Queued(_)));
    let done = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert_eq!(done, Outcome::Done, "{done:?}");

    let entries = lines(&path);
    assert_eq!(
        entries.first().map(|e| e["op"].clone()),
        Some(serde_json::json!("copy"))
    );
    assert_eq!(
        entries.first().map(|e| e["destination"].clone()),
        Some(serde_json::json!(right.display().to_string()))
    );
    assert_eq!(
        entries.last().map(|e| e["kind"].clone()),
        Some(serde_json::json!("result")),
        "итог задачи закрыл намерение: {entries:?}"
    );
    assert!(shell.recovery_items().expect("чтение журнала").is_empty());
}
