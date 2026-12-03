//! Одинаковые файлы (`FM-61`): поиск — отчёт, удаление — по выбору человека и в корзину.
//!
//! Главное, что здесь проверяется: отчёт даёт группы, ничего не меняя на диске; удаление из отчёта
//! идёт обычной дверью (в корзину) и **никогда** не оставляет группу без единой копии.

use super::*;

fn dir_with_duplicates(tag: &str) -> PathBuf {
    let dir = work_dir(tag);
    std::fs::write(dir.join("a.txt"), b"same bytes").expect("файл");
    std::fs::write(dir.join("b.txt"), b"same bytes").expect("файл");
    // Тот же размер, другие байты — не дубликат.
    std::fs::write(dir.join("c.txt"), b"same bytez").expect("файл");
    dir
}

fn search(shell: &mut Shell, confirm: tn_fs::dupes::Confirm) -> tn_fs::dupes::DupeReport {
    assert!(matches!(shell.find_duplicates(confirm), Outcome::Queued(_)));
    let finished = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(
        !matches!(finished, Outcome::Error(_)),
        "задача прошла: {finished:?}"
    );
    shell.duplicate_report().cloned().expect("отчёт есть")
}

#[test]
fn the_job_finds_the_group_and_the_state_shows_it() {
    let dir = dir_with_duplicates("dupes-job");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let report = search(&mut shell, tn_fs::dupes::Confirm::Hash);

    assert_eq!(report.groups.len(), 1, "{report:?}");
    let group = &report.groups[0];
    assert_eq!(group.copies(), 2);
    let names: Vec<String> = group
        .members
        .iter()
        .map(|member| member.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(names.contains(&"a.txt".to_string()) && names.contains(&"b.txt".to_string()), "{names:?}");
    assert_eq!(report.state(), tn_fs::OpState::Done);

    let state = shell.state_json();
    assert!(state.contains("\"dupes\":{\"state\":\"done\""), "блок в состоянии: {state}");
    assert!(state.contains("a.txt") && state.contains("b.txt"), "пути видны машине");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_search_changes_nothing_on_disk() {
    let dir = dir_with_duplicates("dupes-readonly");
    let before: Vec<(PathBuf, u64)> = std::fs::read_dir(&dir)
        .expect("каталог")
        .flatten()
        .map(|entry| (entry.path(), entry.metadata().map(|meta| meta.len()).unwrap_or(0)))
        .collect();
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let _ = search(&mut shell, tn_fs::dupes::Confirm::Bytes);
    let mut after: Vec<(PathBuf, u64)> = std::fs::read_dir(&dir)
        .expect("каталог")
        .flatten()
        .map(|entry| (entry.path(), entry.metadata().map(|meta| meta.len()).unwrap_or(0)))
        .collect();
    let mut before = before;
    before.sort();
    after.sort();
    assert_eq!(before, after, "отчёт ничего не создал и не удалил");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removing_a_duplicate_goes_through_the_usual_door_and_the_last_copy_is_refused() {
    let dir = dir_with_duplicates("dupes-remove");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let report = search(&mut shell, tn_fs::dupes::Confirm::Hash);
    let group = report.groups[0].clone();
    let first = group.members[0].path.clone();
    let second = group.members[1].path.clone();

    // Чужой путь — это не «удалить всё подряд»: отчёт знает только своих.
    assert_eq!(
        shell.remove_duplicates(&[dir.join("c.txt")]),
        Outcome::Error(format!("not-in-report: {}", dir.join("c.txt").display()))
    );

    // Обе копии разом — отказ: группа осталась бы без единой копии, это потеря файла, а не уборка.
    assert_eq!(
        shell.remove_duplicates(&[first.clone(), second.clone()]),
        Outcome::Error(format!("last-copy: {}", first.display()))
    );
    assert!(first.exists() && second.exists(), "после отказа не тронуто ничего");

    let outcome = shell.remove_duplicates(&[first.clone()]);
    if let Outcome::Error(ref error) = outcome
        && error.contains("trash")
    {
        eprintln!("корзина недоступна в песочнице: {error}");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    assert_eq!(outcome, Outcome::Done, "{outcome:?}");
    assert!(!first.exists(), "удалённый ушёл из каталога");

    // Файловой отмены в приложении нет (`FM-76`), поэтому возврат — корзина (`FM-77`):
    // удаление из отчёта не одноходовка.
    if let Ok(back) = tn_fs::trashcan::restore(
        std::slice::from_ref(&first),
        &tn_fs::ops::CancelToken::new(),
    ) {
        assert_eq!(back.restored, vec![first.clone()], "{back:?}");
        assert_eq!(
            std::fs::read(&first).expect("вернувшийся файл"),
            b"same bytes",
            "из корзины вернулось то же содержимое"
        );
    }

    // Отчёт показывает диск, а не историю: группа из одной копии — уже не группа, и второй путь
    // из неё удалить нельзя — так последняя копия и остаётся целой.
    assert!(
        shell
            .duplicate_report()
            .expect("отчёт")
            .groups
            .is_empty(),
        "группа перестала быть группой"
    );
    assert_eq!(
        shell.remove_duplicates(&[second.clone()]),
        Outcome::Error(format!("not-in-report: {}", second.display()))
    );
    assert!(second.exists(), "последняя копия на месте");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_hard_link_name_is_never_offered_as_a_duplicate_to_delete() {
    let dir = work_dir("dupes-link");
    let first = dir.join("one.txt");
    let second = dir.join("two.txt");
    std::fs::write(&first, b"linked bytes").expect("файл");
    std::fs::hard_link(&first, &second).expect("жёсткая ссылка");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    // Отчёта ещё нет — удалять «по памяти» нечего.
    assert_eq!(
        shell.remove_duplicates(&[second.clone()]),
        Outcome::Error("no-dupes-report".to_string())
    );
    let report = search(&mut shell, tn_fs::dupes::Confirm::Hash);
    assert!(report.groups.is_empty(), "одна запись под двумя именами — не находка: {report:?}");
    // И в отчёте этого пути нет: второе имя — не дубликат, а та же запись.
    assert_eq!(
        shell.remove_duplicates(&[second.clone()]),
        Outcome::Error(format!("not-in-report: {}", second.display()))
    );
    assert!(second.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
