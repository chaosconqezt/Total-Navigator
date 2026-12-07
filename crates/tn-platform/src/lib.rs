//! Платформенные мелочи, которые нельзя держать в `tn-core` и незачем тащить в окно:
//! системный буфер обмена, запуск терминала в каталоге панели и свободное место
//! на томе.
//!
//! Правило: здесь нет ни модели, ни вида — только «сделай это в системе».
//! Всё, что касается поведения, живёт в `tn-core`/`tn-shell`, а этот крейт
//! подставляет настоящую систему (и включает заглушку, когда её нет).

// Тестам `unwrap`/`expect` разрешены (I26, `docs/INVARIANTS.md`).
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod disk;
pub mod terminal;
pub mod time;

#[cfg(feature = "system")]
pub mod clipboard;

#[cfg(feature = "system")]
pub use clipboard::ArboardClipboard;
