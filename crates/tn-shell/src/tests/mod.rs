//! Тесты оболочки — по семьям, а не одним куском в `lib.rs`.
//! Проверяют поведение через двери `Shell` (то же, чем ходят окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.
//!
//! Здесь то, что общее для файлов папки: помощники (`work_dir`, `shell_with_editor`,
//! `cursor_to`, `picture`…) и маркеры разделов. Их зовут и `editor.rs`/`viewer.rs`
//! через `crate::tests::…`. Сами проверки — в соседних файлах; своих тестов у
//! просмотра `F3` тут нет — они в `src/viewer.rs`.

mod clipboard;
mod dialogs;
mod dirsnapshot;
mod dupes;
mod editor;
mod focus;
mod header;
mod history;
mod layout;
mod measure;
mod ops;
mod pane;
mod panel;
mod pointer;
mod preview;
mod reach;
mod recovery;
mod screens;
mod search;
mod thumbs;
mod tree;
mod view;

use super::*;

pub(crate) fn work_dir(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("tn-shell-{}-{name}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("каталог теста");
    dir
}

// Перенос возможностей редактора из первой версии (F4)

pub(crate) fn shell_with_editor(name: &str, contents: &[u8]) -> (Shell, PathBuf) {
    let dir = work_dir(name);
    let path = dir.join("edit.txt");
    std::fs::write(&path, contents).expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    assert!(matches!(shell.open_edit_path(&path), Outcome::Done));
    (shell, path)
}

/// Успешная запись существующего файла больше не заканчивается отчётом о резерве: прежняя
/// версия убрана, рядом с файлом ничего не осталось. `Done` без диалога — и это проверяется.
pub(crate) fn expect_clean_save(shell: &mut Shell, outcome: Outcome) {
    assert_eq!(outcome, Outcome::Done, "запись без предупреждения");
    assert!(shell.dialog().is_none(), "лишних диалогов после записи нет");
}

// Перенос возможностей просмотра из первой версии (F3)

/// Поставить курсор карточки свойств на строку с именем: строки адресуются
/// в протоколе именем, и тест ходит тем же путём.
#[cfg(unix)]
fn cursor_to_row(shell: &mut Shell, id: &str) {
    let mut guard = 0;
    loop {
        let current = shell
            .dialog()
            .and_then(|dialog| dialog.rows().get(dialog.row_cursor()))
            .map(|row| row.id.clone())
            .unwrap_or_default();
        if current == id {
            return;
        }
        shell.dialog_row_step(1);
        guard += 1;
        assert!(guard < 60, "строка {id} не нашлась");
    }
}

/// Курсор на файл по имени — так тесты не зависят от порядка строк.
fn cursor_to(shell: &mut Shell, name: &str) {
    let rows = shell.pane(Side::Left).rows().len();
    for row in 0..rows {
        if shell.pane(Side::Left).rows()[row].name().to_string_lossy() == name {
            // `set_cursor_row` считает строки с единицы, как `screen`.
            shell.set_cursor_row(row + 1);
            return;
        }
    }
    panic!("в панели нет строки {name}");
}

/// Курсор на файл по имени на нужной панели: `Tab` переключает активную.
fn cursor_to_side(shell: &mut Shell, side: Side, name: &str) {
    if shell.active() != side {
        shell.dispatch(Command::SwitchPane);
    }
    let position = shell
        .pane(side)
        .rows()
        .iter()
        .position(|entry| entry.name().to_string_lossy() == name)
        .unwrap_or_else(|| panic!("в панели нет строки {name}"));
    shell.set_cursor_row(position + 1);
}

// Поиск файлов `Alt+F7`

fn search_shell(name: &str) -> (Shell, PathBuf) {
    let dir = work_dir(name);
    std::fs::create_dir_all(dir.join("sub/deep")).expect("каталог");
    std::fs::write(dir.join("a.rs"), "fn main() {}\n").expect("файл");
    std::fs::write(dir.join("c.txt"), "one\n// needle here\n").expect("файл");
    std::fs::write(dir.join("sub/b.rs"), "").expect("файл");
    std::fs::write(dir.join("sub/deep/y.txt"), "needle\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    (shell, dir)
}

// Системный буфер обмена (`Инструменты`, десять пунктов TC)

fn clipboard_shell(name: &str) -> (Shell, PathBuf) {
    let dir = work_dir(name);
    std::fs::create_dir_all(dir.join("other")).expect("каталог второй панели");
    std::fs::write(dir.join("a.txt"), "a\n").expect("файл");
    std::fs::write(dir.join("b.txt"), "b\n").expect("файл");
    let shell = Shell::new_at(&dir, &dir.join("other"))
        .expect("оболочка")
        .with_clipboard(Box::new(tn_core::clipboard::MemoryClipboard::new()));
    let mut shell = shell;
    shell.settle_scans();
    (shell, dir)
}

// Эскизы и быстрый просмотр `Ctrl+Q`

pub(crate) fn picture(path: &Path) {
    let mut image = image::RgbImage::new(40, 20);
    for (x, _y, pixel) in image.enumerate_pixels_mut() {
        *pixel = image::Rgb([(x % 256) as u8, 90, 200]);
    }
    image
        .save_with_format(path, image::ImageFormat::Png)
        .expect("png");
}

fn media_shell(name: &str) -> (Shell, PathBuf) {
    let dir = work_dir(name);
    picture(&dir.join("wide.png"));
    picture(&dir.join("tall.png"));
    std::fs::write(dir.join("note.txt"), "первая строка\nвторая строка\n").expect("файл");
    let mut shell = Shell::new(&dir).expect("оболочка");
    shell.settle_scans();
    (shell, dir)
}
