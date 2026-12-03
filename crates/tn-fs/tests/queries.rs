//! Сохранённые запросы (`FM-65`): вход поиска на диске, а не результат.
//!
//! Проверяется то, что видно человеку: файл читается обратно, битый файл не роняет старт, корень
//! «текущая панель» разрешается в момент запуска, а запись атомарна.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tn_fs::search::{self, Root, SavedQuery, SearchQuery};

fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tn-queries-{}-{name}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("каталог теста");
    dir
}

fn sample(name: &str, root: Root) -> SavedQuery {
    SavedQuery {
        name: name.to_string(),
        mask: "*.log".to_string(),
        content: Some("ошибка".to_string()),
        shallow: true,
        root,
    }
}

#[test]
fn a_saved_query_reads_back_the_same_and_leaves_no_spare_file() {
    let dir = scratch("roundtrip");
    let path = dir.join("queries.json");
    let queries = vec![sample("логи", Root::Panel), sample("архив", Root::Path(PathBuf::from("/srv/old")))];
    search::save_queries(&path, &queries).expect("запись");

    let loaded = search::load_queries(&path);
    assert_eq!(loaded.note, None, "файл свой — жалоб нет");
    assert_eq!(loaded.queries, queries, "условия вернулись теми же");
    assert!(
        !dir.join(".queries.json.part").exists(),
        "временное имя не остаётся рядом"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_file_is_an_empty_list_and_a_broken_one_is_named_not_swallowed() {
    let dir = scratch("broken");
    let path = dir.join("queries.json");
    let empty = search::load_queries(&path);
    assert!(empty.queries.is_empty());
    assert_eq!(empty.note, None, "«ещё не сохраняли» — это не ошибка");

    std::fs::write(&path, "{ это не json").expect("порча файла");
    let broken = search::load_queries(&path);
    assert!(broken.queries.is_empty(), "битый файл не роняет старт");
    let note = broken.note.unwrap_or_default();
    assert!(
        note.starts_with("файл запросов не прочитан:"),
        "причина названа: {note}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_panel_root_follows_the_panel_and_a_named_path_does_not() {
    let panel = PathBuf::from("/home/tn/work");
    // Искали ровно в панели — запрос следует за человеком.
    let mut query = SearchQuery::new(&panel, "*.log");
    query.content = Some("ошибка".to_string());
    let saved = SavedQuery::from_query("  логи  ", &query, &panel);
    assert_eq!(saved.name, "логи", "имя обрезано по краям");
    assert_eq!(saved.root, Root::Panel);
    assert_eq!(saved.to_query(Path::new("/nowhere/else")).root, PathBuf::from("/nowhere/else"));

    // Искали в другом каталоге — сохраняется путь: иначе запрос молча искал бы не там.
    let other = SearchQuery::new("/srv/logs", "*.log");
    let saved = SavedQuery::from_query("архив", &other, &panel);
    assert_eq!(saved.root, Root::Path(PathBuf::from("/srv/logs")));
    assert_eq!(saved.to_query(&panel).root, PathBuf::from("/srv/logs"));
    let _ = query;
}

#[test]
fn the_conditions_go_to_disk_and_the_results_never_do() {
    let saved = SavedQuery {
        name: "логи".to_string(),
        mask: "*.log".to_string(),
        content: None,
        shallow: false,
        root: Root::Panel,
    };
    let text = search::queries_text(std::slice::from_ref(&saved));
    assert!(!text.contains("hits"), "результатов в файле нет: {text}");
    assert!(text.contains("\"version\": 1"), "версия названа: {text}");
    assert_eq!(search::parse_queries(&text).expect("разбор"), vec![saved]);
}

#[test]
fn an_occupied_temporary_name_is_preserved_and_old_content_is_retained() {
    // Чужое временное имя не трогаем; старое содержимое остаётся в назначении или резерве.
    let dir = scratch("atomic");
    let path = dir.join("queries.json");
    search::save_queries(&path, &[sample("первый", Root::Panel)]).expect("первая запись");
    let before = std::fs::read_to_string(&path).expect("файл после первой записи");

    // Занятое старое временное имя остаётся нетронутым; теперь выбирается следующее имя.
    // На ОС без атомарного резервирования обновление может отказаться, но прежняя версия
    // должна остаться либо в назначении, либо в названном резерве.
    let spare = dir.join(format!(".queries.json.part.{}", std::process::id()));
    std::fs::create_dir_all(&spare).expect("каталог на месте временного имени");
    let outcome = search::save_queries(&path, &[sample("второй", Root::Panel)]);
    assert!(spare.is_dir(), "чужой каталог не удалён");
    let backup = std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().path())
        .find(|path| path.file_name().unwrap().to_string_lossy().starts_with(".tn-backup-"));
    match outcome {
        Ok(warnings) => {
<<<<<<< HEAD
            // Успешная запись не оставляет резерва прежней версии рядом с файлом настроек.
            assert!(backup.is_none(), "резерв убран: {backup:?}");
            assert!(warnings.is_empty(), "{warnings:?}");
=======
            let backup = backup.expect("прежняя версия сохранена");
            assert_eq!(std::fs::read_to_string(&backup).unwrap(), before);
            assert!(warnings.iter().any(|note| note.contains(&backup.display().to_string())));
>>>>>>> d563ceb3b9dce1ca7384a4759d7b5f45597e259b
            assert!(std::fs::read_to_string(&path).unwrap().contains("второй"));
        }
        Err(_) => {
            let preserved = backup.unwrap_or(path.clone());
            assert_eq!(std::fs::read_to_string(preserved).unwrap(), before,
                "предыдущая версия не потеряна при отказе");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
