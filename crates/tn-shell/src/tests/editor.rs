//! Правка `F4` со стороны оболочки — тесты оболочки, вынесенные из `lib.rs`.
//!
//! Проверяют поведение через двери `Shell` (то же, чем ходит окно и протокол), а не
//! устройство кода: красный тест здесь — факт о поведении.

use super::*;

#[test]
fn read_only_refuses_f2_and_line_endings_but_still_reloads() {
    let (mut shell, path) = shell_with_editor("readonly", b"one\ntwo\n");
    assert!(!shell.editor_read_only());
    assert!(matches!(shell.editor_set_read_only(true), Outcome::Done));
    shell.editor_type("X");
    assert_eq!(shell.editor_save(), Outcome::Error("read-only".to_string()));
    assert_eq!(
        shell.editor_toggle_line_ending(),
        Outcome::Error("read-only".to_string())
    );
    assert_eq!(
        std::fs::read(&path).expect("файл цел"),
        b"one\ntwo\n",
        "режим «только чтение» ничего не записал"
    );
    // Перечитывание — не правка: оно разрешено и снимает грязь.
    assert!(matches!(shell.editor_reload_force(), Outcome::Done));
    assert!(
        !shell
            .editor()
            .map(|editor| editor.is_dirty())
            .unwrap_or(true)
    );
}

#[test]
fn switching_encoding_needs_a_clean_buffer_and_redecodes_the_same_bytes() {
    // «Привет» в Windows-1251: без смены кодировки это не текст, а мусор.
    let (mut shell, _path) = shell_with_editor("encoding", &[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]);
    assert!(matches!(
        shell.editor_set_encoding("Windows-1251"),
        Outcome::Done
    ));
    let text = shell
        .editor()
        .map(|editor| editor.buffer().text())
        .unwrap_or_default();
    assert_eq!(text, "Привет");
    assert_eq!(
        shell.editor().map(|editor| editor.encoding().label()),
        Some("Windows-1251")
    );

    // Грязный буфер: текст уже не те байты, перекодировать нечего.
    shell.editor_type("!");
    assert!(matches!(
        shell.editor_set_encoding("UTF-8"),
        Outcome::Error(ref message) if message.starts_with("encoding-locked")
    ));
    assert_eq!(
        shell.editor().map(|editor| editor.encoding().label()),
        Some("Windows-1251"),
        "отказ не меняет кодировку"
    );
}

#[test]
fn a_save_refuses_a_file_changed_on_disk_and_overwrite_wins_when_asked() {
    let (mut shell, path) = shell_with_editor("conflict", b"mine\n");
    shell.editor_type("!");
    std::fs::write(&path, b"theirs\n").expect("правка снаружи");
    // Первый `F2` — вопрос, а не молчаливая запись и не код в пустоту.
    assert_eq!(
        shell.editor_save(),
        Outcome::Question("Файл изменён снаружи".to_string())
    );
    assert_eq!(
        std::fs::read(&path).expect("файл"),
        b"theirs\n",
        "чужое не затёрто"
    );
    // Сознательная перезапись — «Заменить» в этом вопросе (и та же дверь
    // `editor overwrite`, которой пользуется протокол).
    assert_eq!(shell.dialog_choose(Choice::Overwrite), Outcome::Done);
    assert_eq!(std::fs::read(&path).expect("файл"), b"!mine\n");
    assert!(
        !shell
            .editor()
            .map(|editor| editor.is_dirty())
            .unwrap_or(true)
    );
}

#[test]
fn ignore_external_change_hides_the_banner_once_and_keeps_the_buffer() {
    let (mut shell, path) = shell_with_editor("ignore", b"mine\n");
    shell.editor_type("!");
    std::fs::write(&path, b"theirs\n").expect("правка снаружи");
    assert!(shell.watch_editor_now(), "правка снаружи видна");
    assert!(shell.editor_external_change());
    assert!(matches!(
        shell.editor_ignore_external_change(),
        Outcome::Done
    ));
    assert!(
        !shell.watch_editor_now(),
        "принятую метку не показываем второй раз"
    );
    assert_eq!(
        shell
            .editor()
            .map(|editor| editor.buffer().text())
            .unwrap_or_default(),
        "!mine\n",
        "буфер остался наш"
    );
    // Баннер скрыт, но `F2` всё равно спросит: чужое не затирается молча.
    assert_eq!(
        shell.editor_save(),
        Outcome::Question("Файл изменён снаружи".to_string())
    );
    assert_eq!(shell.dialog_choose(Choice::Cancel), Outcome::Done);
}

#[test]
fn line_endings_switch_marks_dirty_and_survives_a_save() {
    let (mut shell, path) = shell_with_editor("eol", b"one\ntwo\n");
    assert_eq!(
        shell.editor().map(|editor| editor.line_ending()),
        Some(tn_fs::LineEnding::Lf)
    );
    assert!(matches!(shell.editor_toggle_line_ending(), Outcome::Done));
    assert_eq!(
        shell.editor().map(|editor| editor.line_ending()),
        Some(tn_fs::LineEnding::Crlf)
    );
    assert!(
        shell
            .editor()
            .map(|editor| editor.is_dirty())
            .unwrap_or(false),
        "смена концов строк — изменение файла"
    );
    assert!(matches!(shell.editor_save(), Outcome::Done));
    let written = std::fs::read(&path).expect("файл");
    assert_eq!(written, b"one\r\ntwo\r\n");
    // Неизвестное имя — отказ, а не «ближайшее похожее».
    assert!(matches!(
        shell.editor_set_line_ending("CR"),
        Outcome::Error(ref message) if message.starts_with("unknown-line-ending")
    ));
}
