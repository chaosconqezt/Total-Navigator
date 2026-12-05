//! Один фокус, один переход, одно слежение (`FM-48`).
//!
//! Аудит F3/F4 показал три места, где два окна текста решали за человека: клавиша
//! всегда шла правке (порядок «правка, потом просмотр» был зашит), переход к строке
//! жил двумя кодами, а «изменился снаружи» просмотр не умел принять. Здесь проверки
//! на каждое: фокус называет окно, ключ `@viewer` уводит клавишу туда, отказ перехода
//! у обоих окон один, и метку файла принимают обе двери.

use super::*;
use tn_core::winmenu::WindowKind;

/// Файл на сорок строк: окно теста низкое, поэтому прокрутка видна в `scroll`.
fn shell_with_forty(name: &str) -> (Shell, PathBuf) {
    let dir = work_dir(name);
    let path = dir.join("long.txt");
    let text: String = (1..=40).map(|line| format!("строка {line}\n")).collect();
    std::fs::write(&path, text).expect("файл");
    let mut shell = Shell::with_scans(&dir, &dir, ScanPool::default()).expect("оболочка");
    shell.settle_scans();
    (shell, path)
}

/// Фокус из `state`, а не из памяти: агент читает именно это поле.
fn focus_of(shell: &Shell) -> Option<String> {
    let state: serde_json::Value = serde_json::from_str(&shell.state_json()).expect("state — json");
    state["text"]["focus"].as_str().map(|text| text.to_string())
}

/// Клавиша, назвавшая окно, не уходит соседнему окну — даже если оно открыто первым.
#[test]
fn a_key_named_for_a_window_goes_there() {
    let (mut shell, path) = shell_with_forty("focus-key");
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    assert_eq!(shell.open_view_path(&path), Outcome::Done);
    // Высоту окна задаём после открытия: `open_view_path` сбрасывает её на экран TUI.
    shell.set_viewer_rows(Some(4));
    let before_row = shell.editor().expect("правка").cursor().0;
    assert_eq!(shell.viewer().expect("просмотр").scroll(), 0);

    // Просмотр стоит первым по фокусу (его открыли последним): стрелка листает его,
    // каретка правки стоит где стояла.
    assert_eq!(shell.press_in(WindowKind::Viewer, "down"), Outcome::Done);
    assert_eq!(shell.press_in(WindowKind::Viewer, "down"), Outcome::Done);
    assert_eq!(shell.viewer().expect("просмотр").scroll(), 2);
    assert_eq!(shell.editor().expect("правка").cursor().0, before_row);

    // Клавиша, назвавшая правку, уходит правке — и фокус переезжает за ней.
    assert_eq!(shell.press_in(WindowKind::Editor, "down"), Outcome::Done);
    assert_eq!(shell.editor().expect("правка").cursor().0, before_row + 1);
    assert_eq!(shell.viewer().expect("просмотр").scroll(), 2);
    assert_eq!(focus_of(&shell).as_deref(), Some("editor"));

    // `Esc` в форме `@viewer` закрывает просмотр; правка с её буфером остаётся.
    assert_eq!(shell.press_in(WindowKind::Viewer, "escape"), Outcome::Done);
    assert!(shell.viewer().is_none(), "просмотр закрыт");
    assert!(
        shell.editor().is_some(),
        "правку `Esc` просмотра не трогает"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("каталог"));
}

/// В GUI просмотр (`F3`) и правка (`F4`) открываются в любом порядке и работают параллельно.
#[test]
fn viewer_and_editor_coexist_in_any_order_and_main_window_keeps_its_keys() {
    let (mut shell, path) = shell_with_forty("focus-both");
    assert_eq!(shell.open_view_path(&path), Outcome::Done);
    assert!(shell.viewer().is_some(), "просмотр открылся первым");

    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    assert!(shell.editor().is_some(), "правка открылась");
    assert!(
        shell.viewer().is_some(),
        "открытие правки больше не закрывает просмотр"
    );

    // Главное окно при открытом `F4` продолжает управлять панелями, а `F3` обновляет просмотр.
    shell.pane_mut(Side::Left).set_cursor(1);
    assert_eq!(shell.press_main("f3"), Outcome::Done);
    assert!(shell.viewer().is_some());
    assert!(shell.editor().is_some());

    let _ = std::fs::remove_dir_all(path.parent().expect("каталог"));
}

/// `state.text.focus` называет окно: `viewer`, `editor` или `null`.
#[test]
fn state_text_focus_names_the_window_that_got_the_key() {
    let (mut shell, path) = shell_with_forty("focus-state");
    assert_eq!(focus_of(&shell), None, "окон нет — фокуса нет");

    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    assert_eq!(focus_of(&shell).as_deref(), Some("editor"));
    // Просмотр открывается вторым и забирает фокус: он — последний. (Обратный
    // порядок невозможен: `open_edit_path` гасит просмотр, а не наоборот.)
    assert_eq!(shell.open_view_path(&path), Outcome::Done);
    assert_eq!(focus_of(&shell).as_deref(), Some("viewer"));

    // `key @viewer down` — не только клавиша, но и фокус: следующая уйдёт туда же.
    assert_eq!(shell.press_in(WindowKind::Viewer, "down"), Outcome::Done);
    assert_eq!(focus_of(&shell).as_deref(), Some("viewer"));
    assert_eq!(shell.viewer_close(), Outcome::Done);
    assert_eq!(
        focus_of(&shell).as_deref(),
        Some("editor"),
        "фокус ушёл оставшемуся окну, а не в пустоту"
    );
    assert_eq!(shell.close_editor_now(), Outcome::Done);
    assert_eq!(focus_of(&shell), None);
    let _ = std::fs::remove_dir_all(path.parent().expect("каталог"));
}

/// Переход к строке — один код на два окна и один отказ.
#[test]
fn one_goto_for_both_windows() {
    let (mut shell, path) = shell_with_forty("focus-goto");
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    assert_eq!(shell.open_view_path(&path), Outcome::Done);
    // Высоту окна задаём после открытия: `open_view_path` сбрасывает её на экран TUI.
    shell.set_viewer_rows(Some(4));

    // Строка — у обоих окон.
    assert_eq!(shell.goto_text(WindowKind::Viewer, "12"), Outcome::Done);
    assert!(shell.viewer().expect("просмотр").scroll() >= 8);
    assert_eq!(shell.goto_text(WindowKind::Editor, "7"), Outcome::Done);
    assert_eq!(shell.editor().expect("правка").cursor().0, 6);

    // Отказ за пределом — тот же код, что у двери самого окна: общий разбор не
    // переписывает ответ, а зовёт его. У правки строк на одну больше (пустая после
    // последнего перевода), поэтому сравниваем с дверями, а не друг с другом.
    assert_eq!(
        shell.goto_text(WindowKind::Viewer, "99"),
        shell.viewer_goto("99")
    );
    assert_eq!(
        shell.goto_text(WindowKind::Editor, "99"),
        shell.editor_goto_line(99)
    );
    assert!(matches!(
        shell.goto_text(WindowKind::Viewer, "99"),
        Outcome::Error(ref error) if error.starts_with("line-out-of-range: 99 (1..=")
    ));

    // Смещение понимает только hex-вид: буфер правки — строки, а не байты.
    assert_eq!(
        shell.goto_text(WindowKind::Editor, "0x80"),
        Outcome::Error("not-hex-view".to_string())
    );
    // Тот же `0x80` в текстовом просмотре — тот же отказ, что у `Ctrl+G`: не hex-вид.
    assert_eq!(
        shell.goto_text(WindowKind::Viewer, "0x80"),
        Outcome::Error("not-a-hex-view".to_string())
    );
    // Мусор — тоже одинаково.
    assert_eq!(
        shell.goto_text(WindowKind::Editor, ""),
        Outcome::Error("bad-line: empty".to_string())
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("каталог"));
}

/// «Игнорировать» у просмотра — та же дверь, что у правки: метка принята, баннер погас.
#[test]
fn the_view_ignores_an_external_change_like_the_editor() {
    let (mut shell, path) = shell_with_forty("focus-ignore");
    assert_eq!(shell.open_edit_path(&path), Outcome::Done);
    assert_eq!(shell.open_view_path(&path), Outcome::Done);

    // Снаружи дописали строку — оба окна видят изменение.
    std::fs::write(
        &path,
        (1..=41)
            .map(|line| format!("строка {line}\n"))
            .collect::<String>(),
    )
    .expect("файл изменился");
    assert!(shell.watch_viewer_now(), "просмотр видит правку снаружи");
    assert!(shell.viewer().expect("просмотр").external_change);
    assert!(shell.watch_editor_now(), "правка её тоже видит");
    assert!(shell.editor().expect("правка").external_change);

    // «Игнорировать» у просмотра: баннер гаснет и второй раз не вспыхивает.
    assert_eq!(shell.viewer_ignore_external_change(), Outcome::Done);
    assert!(!shell.viewer().expect("просмотр").external_change);
    assert!(
        !shell.watch_viewer_now(),
        "принятую метку не показываем снова"
    );

    // Правка живёт своим ответом: её метку никто не принимал.
    assert!(shell.watch_editor_now());

    // Файл изменился ещё раз — окно снова говорит.
    std::fs::write(
        &path,
        (1..=42)
            .map(|line| format!("строка {line}\n"))
            .collect::<String>(),
    )
    .expect("файл изменился снова");
    assert!(shell.watch_viewer_now(), "новая метка — новое сообщение");

    // У справки файла нет: «изменился» там означало бы «файла нет».
    assert_eq!(
        shell.open_sheet(tn_core::help::Sheet::Markdown),
        Outcome::Done
    );
    assert!(!shell.watch_viewer_now());
    assert_eq!(
        shell.viewer_ignore_external_change(),
        Outcome::Error("help-not-a-file".to_string())
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("каталог"));
}
