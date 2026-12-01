//! Системный буфер под фичей `system`: проверяется только шов, а не содержимое
//! чужого буфера. Тест не пишет в настоящий буфер, если системы нет — тогда он
//! подтверждает отказ, а не падает.

#![cfg(feature = "system")]

use tn_core::clipboard::{NullClipboard, SystemClipboard};
use tn_platform::ArboardClipboard;

#[test]
fn arboard_clipboard_answers_without_panicking() {
    let mut clipboard = ArboardClipboard::default();
    // В CI и в ssh графической сессии нет: запись обязана вернуть отказ,
    // а не панику и не «тихий успех».
    match clipboard.set_text("tn: проверка буфера") {
        Ok(()) => assert_eq!(
            clipboard.get_text().as_deref(),
            Ok("tn: проверка буфера"),
            "записали — читаем то же"
        ),
        Err(error) => assert!(error.starts_with("no-clipboard"), "{error}"),
    }
}

#[test]
fn null_clipboard_is_the_same_door_as_the_system_one() {
    // Обе реализации — один трейт: окно и тест ходят одной дверью.
    let mut null = NullClipboard;
    let as_trait: &mut dyn SystemClipboard = &mut null;
    assert_eq!(as_trait.set_text("x"), Err("no-clipboard".to_string()));
}

