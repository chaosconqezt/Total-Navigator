//! Ветка (`Ctrl+B`): все файлы вложенных каталогов плоским списком — перенос из
//! первой версии (`fm-fs/src/scanner.rs::scan_branch`).
//!
//! Тест сторожит три обещания: каталоги не попадают в список, имя строки — путь
//! от корня, а ссылка на каталог не превращает обход в бесконечный.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use tn_fs::scan_branch;

fn tree(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("tn-branch-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("sub/deep")).unwrap();
    fs::write(root.join("top.txt"), b"top").unwrap();
    fs::write(root.join("sub/mid.txt"), b"mid").unwrap();
    fs::write(root.join("sub/deep/bottom.txt"), b"bottom").unwrap();
    root
}

#[test]
fn the_branch_lists_nested_files_with_their_path_from_the_root() {
    let root = tree("names");
    let mut names: Vec<String> = scan_branch(&root)
        .unwrap()
        .entries
        .iter()
        .map(|entry| entry.display().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["sub/deep/bottom.txt", "sub/mid.txt", "top.txt"],
        "каталоги не в списке, подпись — путь от корня"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_branch_keeps_the_real_paths_so_rows_can_be_opened() {
    let root = tree("paths");
    let entries = scan_branch(&root).unwrap().entries;
    let bottom = entries
        .iter()
        .find(|entry| entry.display() == "sub/deep/bottom.txt")
        .expect("вложенный файл есть в ветке");
    // Путь настоящий: по нему файл открывается, копируется и удаляется.
    assert!(bottom.path().ends_with(Path::new("sub/deep/bottom.txt")));
    assert!(bottom.path().is_file());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn the_branch_does_not_follow_directory_links() {
    let root = tree("links");
    // Ссылка на собственный родитель: без защиты обход замкнулся бы навсегда.
    std::os::unix::fs::symlink(&root, root.join("sub/loop")).unwrap();
    let scan = scan_branch(&root).unwrap();
    assert!(scan.is_complete(), "ссылка не делает список неполным");
    let entries = scan.entries;
    assert!(
        !entries.iter().any(|entry| entry.display().contains("loop/")),
        "по ссылке на каталог обход не идёт"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_file_is_not_a_branch() {
    let root = tree("notdir");
    assert!(scan_branch(&root.join("top.txt")).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_branch_deeper_than_the_limit_says_so_instead_of_hiding_it() {
    // Предел вложенности — не повод промолчать: каталог, в который обход не
    // пошёл, назван в `failed`, иначе список читался бы как полный.
    let root = tree("depth");
    let mut deep = root.clone();
    for step in 0..(tn_fs::MAX_BRANCH_DEPTH + 2) {
        deep = deep.join(format!("d{step}"));
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("bottom.txt"), b"bottom").unwrap();
    let scan = scan_branch(&root).unwrap();
    assert!(!scan.is_complete(), "глубже предела — список неполон");
    assert!(
        scan.failed.iter().any(|(_, why)| why.contains("уровней")),
        "причина названа: {:?}",
        scan.failed
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn an_unreadable_directory_is_named_and_the_rest_of_the_branch_is_kept() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tree("locked");
    let locked = root.join("sub");
    // Корень читается, а вложенный каталог — нет: так выглядит чужой каталог
    // внутри своей папки. Под root права не мешают — тогда тест ничего не
    // утверждает про отказ, и это честно сказано вслух.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&locked).is_ok();
    let scan = scan_branch(&root).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        eprintln!("под root права 000 не мешают чтению — проверка отказа пропущена");
    } else {
        assert!(!scan.is_complete(), "непрочитанный каталог виден в отчёте");
        assert!(
            scan.failed.iter().any(|(path, _)| path == Path::new("sub")),
            "назван путём от корня: {:?}",
            scan.failed
        );
        assert!(
            scan.entries.iter().any(|entry| entry.display() == "top.txt"),
            "остальное дерево на месте"
        );
    }
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_root_that_cannot_be_read_is_an_error_not_an_empty_branch() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tree("locked-root");
    let scan_root = root.join("sub");
    fs::set_permissions(&scan_root, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&scan_root).is_ok();
    let result = scan_branch(&scan_root);
    fs::set_permissions(&scan_root, fs::Permissions::from_mode(0o755)).unwrap();
    if !readable {
        assert!(result.is_err(), "нечитаемый корень — ошибка, а не пустая ветка");
    }
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_searched_is_named_as_unread_instead_of_empty() {
    use std::os::unix::fs::PermissionsExt;

    let root = tree("noperm");
    let locked = root.join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("hidden.txt"), b"inside").unwrap();
    // Право на чтение есть, права «искать» (x) нет: `read_dir` отдаёт имена, а метаданные
    // элементов не читаются. Раньше такие элементы молча выпадали, и список выглядел полным.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o400)).unwrap();

    let scan = scan_branch(&root).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(!scan.is_complete(), "обход неполон, и это видно");
    assert!(
        scan.failed
            .iter()
            .any(|(path, reason)| path.starts_with("locked") && reason.contains("метаданные")),
        "причина названа путём от корня: {:?}",
        scan.failed
    );
    let _ = fs::remove_dir_all(&root);
}
