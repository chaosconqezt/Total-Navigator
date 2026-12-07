//! Снимок каталога: снять, сравнить, назвать разницу.
//!
//! Работа — в очереди задач: тесты гоняют её до конца (`wait_jobs`) и смотрят, что вышло.
//! Снимки пишутся в `config::dir()` — общий каталог настроек, поэтому тесты снимают и убирают
//! только те файлы, что назвали сами, и не трогают чужие.

use super::*;
use tn_fs::dirsnapshot;

fn dir_with_files(tag: &str) -> PathBuf {
    let dir = work_dir(tag);
    std::fs::write(dir.join("keep.bin"), vec![0u8; 10]).expect("файл");
    std::fs::create_dir_all(dir.join("sub")).expect("каталог");
    std::fs::write(dir.join("sub/inner.bin"), vec![0u8; 20]).expect("файл");
    dir
}

/// Имя, которого заведомо нет: `pid` и метка делают его уникальным между запусками.
fn unique_name(tag: &str) -> String {
    format!("тест-{tag}-{}", std::process::id())
}

fn drop_snapshot(name: &str) {
    if let Ok(path) = dirsnapshot::snapshot_path(name) {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn taking_a_snapshot_writes_it_and_the_state_names_it() {
    let dir = dir_with_files("take");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let name = unique_name("take");

    assert!(matches!(shell.dirsnapshot_take(&name), Outcome::Queued(_)));
    let finished = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(!matches!(finished, Outcome::Error(_)), "{finished:?}");

    let taken = shell.dirsnapshot_last_taken().expect("снимок снят");
    assert_eq!(taken.name, name);
    assert!(taken.saved, "и записан на диск");
    assert!(taken.error.is_none(), "{:?}", taken.error);
    // Сам снимок: два файла и каталог, весит столько, сколько файлы.
    let made = taken.made.as_ref().expect("данные есть");
    assert_eq!(made.entries.len(), 3, "{:?}", made.entries);
    assert_eq!(dirsnapshot::snapshot_bytes(made), 30);
    assert!(dirsnapshot::snapshot_path(&name).unwrap().exists());
    // И в `state` он тоже назван.
    assert!(shell
        .dirsnapshot_names()
        .expect("имена снимков читаются")
        .contains(&name));
    drop_snapshot(&name);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn comparing_names_added_removed_and_modified() {
    let dir = dir_with_files("compare");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let name = unique_name("compare");
    assert!(matches!(shell.dirsnapshot_take(&name), Outcome::Queued(_)));
    let _ = shell.wait_jobs(std::time::Duration::from_secs(30));

    // Меняем каталог: файл растёт, один добавляется, один исчезает.
    std::fs::write(dir.join("keep.bin"), vec![0u8; 99]).expect("перезапись");
    std::fs::write(dir.join("new.bin"), vec![0u8; 5]).expect("новый");
    std::fs::remove_file(dir.join("sub/inner.bin")).expect("удалить");

    assert!(matches!(
        shell.dirsnapshot_compare(&name, false),
        Outcome::Queued(_)
    ));
    let finished = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(!matches!(finished, Outcome::Error(_)), "{finished:?}");

    let (reported, diff) = shell.dirsnapshot_report().expect("отчёт сравнения");
    assert_eq!(reported, name);
    assert_eq!(diff.added, vec![PathBuf::from("new.bin")]);
    assert_eq!(diff.removed, vec![PathBuf::from("sub/inner.bin")]);
    assert_eq!(diff.modified.len(), 1, "{:?}", diff.modified);
    assert_eq!(diff.modified[0].0, PathBuf::from("keep.bin"));
    assert!(
        diff.notes
            .iter()
            .any(|note| note.contains("переименование")),
        "оговорка про переименование на месте: {:?}",
        diff.notes
    );
    drop_snapshot(&name);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn comparing_without_a_snapshot_says_to_take_one_first() {
    // Нет снимка — это не «каталог не менялся»: ответ говорит, что делать.
    let dir = dir_with_files("no-snapshot");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let name = unique_name("absent");
    drop_snapshot(&name);
    assert!(matches!(
        shell.dirsnapshot_compare(&name, false),
        Outcome::Queued(_)
    ));
    let finished = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(
        matches!(finished, Outcome::Error(_)),
        "отсутствие снимка — ошибка, а не пустой отчёт: {finished:?}"
    );
    assert!(
        shell.dirsnapshot_report().is_none(),
        "отчёта сравнения нет: сравнивать было не с чем"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_second_take_under_the_same_name_does_not_overwrite_silently() {
    // Съёмка не перезаписывает: иначе точка отсчёта исчезла бы молча.
    let dir = dir_with_files("free-name");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let name = unique_name("free");
    // Занять имя файлом.
    let path = dirsnapshot::snapshot_path(&name).unwrap();
    std::fs::create_dir_all(path.parent().expect("каталог")).expect("каталог снимков");
    std::fs::write(&path, "{}").expect("занять имя");
    let free = shell.dirsnapshot_free_name(&name).unwrap();
    assert_ne!(free, name, "имя занято — предлагается другое: {free}");
    assert!(free.starts_with(&name), "и оно рядом: {free}");
    // Второй take под тем же именем — отказ, а не перезапись: файл не тронут.
    let before = std::fs::read(&path).expect("занятый файл");
    assert!(
        matches!(shell.dirsnapshot_take_at(&dir, &name), Outcome::Error(ref code) if code.starts_with("snapshot-exists")),
        "повторный take под занятым именем отказывает"
    );
    assert_eq!(
        std::fs::read(&path).expect("файл после отказа"),
        before,
        "занятый снимок не перезаписан"
    );
    drop_snapshot(&name);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_snapshot_file_can_be_deleted_and_a_missing_one_is_named() {
    let dir = dir_with_files("delete");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    let name = unique_name("delete");
    assert!(matches!(shell.dirsnapshot_take(&name), Outcome::Queued(_)));
    let _ = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(shell.dirsnapshot_exists(&name).unwrap());

    assert_eq!(shell.dirsnapshot_delete(&name), Outcome::Done);
    assert!(!shell.dirsnapshot_exists(&name).unwrap(), "файл удалён");
    // Второй раз — честный отказ с именем, а не тихое «готово».
    assert_eq!(
        shell.dirsnapshot_delete(&name),
        Outcome::Error(format!("no-snapshot: {name}"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// **Снимок достижим из окна одной дверью**.
///
/// Повод: девять дверей `snapshot` были первыми (I16), а из окна нельзя было нажать ни
/// одной — отчёт рисовался, но открыть его было нечем. `dir_snapshot` — вход из окна:
/// первое нажатие снимает, второе сравнивает. Проверяется именно это правило, а не
/// устройство: состояние решает, что сделает клавиша, и подпись пункта меню говорит то же.
#[test]
fn the_window_door_takes_a_snapshot_then_compares_with_it() {
    let dir = dir_with_files("window-door");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    assert!(
        !shell.dir_snapshot_ready(),
        "до снимка каталога вход из окна ничего не сравнит"
    );
    assert_eq!(shell.dir_snapshot_title(), "Снять снимок каталога");

    // Первое нажатие — съёмка. Имя выбирается свободное, имя каталога — для читаемости.
    assert!(matches!(shell.dir_snapshot(), Outcome::Queued(_)));
    let finished = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(!matches!(finished, Outcome::Error(_)), "{finished:?}");

    let taken = shell.dirsnapshot_last_taken().expect("снимок снят");
    let name = taken.name.clone();
    assert_eq!(taken.root, dir, "снят каталог активной панели");
    assert!(taken.error.is_none(), "{:?}", taken.error);

    // Второе нажатие — сравнение: подпись уже другая, и это то, что увидит человек.
    assert!(shell.dir_snapshot_ready());
    assert_eq!(shell.dir_snapshot_title(), "Сравнить со снимком");
    assert!(matches!(shell.dir_snapshot(), Outcome::Queued(_)));
    let finished = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(!matches!(finished, Outcome::Error(_)), "{finished:?}");

    let (compared, diff) = shell.dirsnapshot_report().expect("сравнение состоялось");
    assert_eq!(
        compared, name,
        "сравнение с тем снимком, что снял вход из окна"
    );
    assert!(
        diff.added.is_empty(),
        "ничего не менялось — ничего не добавилось"
    );
    assert!(diff.removed.is_empty());
    assert!(diff.modified.is_empty());
    // Сравнение открывает отчёт; закрываем его, как сделал бы человек, прежде чем повторить вход.
    assert_eq!(shell.dialog_choose(Choice::Ok), Outcome::Done);

    // Изменение видно следующим нажатием: дописать файл — и сравнение говорит `modified`.
    std::fs::write(dir.join("keep.bin"), vec![1u8; 11]).expect("файл изменён");
    assert!(matches!(shell.dir_snapshot(), Outcome::Queued(_)));
    let finished = shell.wait_jobs(std::time::Duration::from_secs(30));
    assert!(!matches!(finished, Outcome::Error(_)), "{finished:?}");
    let (_, diff) = shell.dirsnapshot_report().expect("сравнение состоялось");
    assert_eq!(diff.modified.len(), 1, "изменённый файл назван: {diff:?}");
    assert!(
        diff.modified[0].0.ends_with("keep.bin"),
        "назван именно изменённый: {:?}",
        diff.modified[0].0
    );

    drop_snapshot(&name);
    let _ = std::fs::remove_dir_all(&dir);
}
