//! Системный буфер под фичей `system`. Контрактные тесты используют `NullClipboard`;
//! единственный тест настоящего буфера — opt-in и сначала сохраняет его содержимое для
//! восстановления. При аварийном завершении процесса восстановление, конечно, не гарантируется.

#![cfg(feature = "system")]

use tn_core::clipboard::{NullClipboard, SystemClipboard};
use tn_platform::ArboardClipboard;

#[test]
#[ignore = "пишет в системный буфер; только вручную с TN_RUN_REAL_CLIPBOARD_TEST=1"]
fn arboard_clipboard_answers_without_panicking() {
    assert_eq!(
        std::env::var("TN_RUN_REAL_CLIPBOARD_TEST").as_deref(),
        Ok("1"),
        "явно разрешите тест реального буфера"
    );
    let mut clipboard = ArboardClipboard::default();
    // До первой записи обязательно читаем исходное значение: если это невозможно,
    // безопаснее завершиться, не изменяя буфер пользователя.
    let original = clipboard
        .get_text()
        .expect("прочитать исходный буфер перед opt-in smoke-тестом");
    let written = clipboard.set_text("tn: проверка буфера");
    let observed = written
        .as_ref()
        .ok()
        .and_then(|_| clipboard.get_text().ok());
    // Восстановить до assertions: даже провал проверки не оставляет маркер в буфере.
    let restored = clipboard.set_text(&original);
    assert!(
        restored.is_ok(),
        "не удалось восстановить исходный буфер: {restored:?}"
    );
    assert!(
        written.is_ok(),
        "запись в системный буфер отказала: {written:?}"
    );
    assert_eq!(observed.as_deref(), Some("tn: проверка буфера"));
}

#[test]
fn null_clipboard_is_the_same_door_as_the_system_one() {
    // Обе реализации — один трейт: окно и тест ходят одной дверью.
    let mut null = NullClipboard;
    let as_trait: &mut dyn SystemClipboard = &mut null;
    assert_eq!(as_trait.set_text("x"), Err("no-clipboard".to_string()));
}
