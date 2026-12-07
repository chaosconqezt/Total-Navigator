//! Слой представления Total Navigator.
//!
//! Всё, что можно проверить без GPU, живёт здесь и тестируется обычным `cargo test`; код
//! GPUI — за фичей `gui` и проверяется только компиляцией (`docs/HEADLESS.md`,
//! «Проверяемое без GPUI»). Логика нажатий сюда не попадает никогда: клавиши, меню,
//! диалоги и операции решает `tn-shell`, а `tn-ui` только раскладывает его состояние в
//! строки, роли и токены темы.

// Тестам `unwrap`/`expect` разрешены (I26, `docs/INVARIANTS.md`).
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod input;
pub mod roles;
pub mod view;

/// Слой GPUI: собирается фичей `gui`, чтобы обычные тесты не тянули GPU-стек.
#[cfg(feature = "gui")]
pub mod gui;
/// Отдельные окна просмотра и правки (`F3`/`F4`) — перенос первой версии.
#[cfg(feature = "gui")]
pub mod windows;
/// Выпадающее меню — один компонент для меню панелей и меню окон `F3`/`F4`.
#[cfg(feature = "gui")]
pub(crate) mod dropdown;
/// Полоса заголовка семейной темы — одна на главное окно и окна `F3`/`F4`.
#[cfg(feature = "gui")]
pub(crate) mod titlebar;
/// Модальные диалоги и кнопки из темы — один компонент для панелей и окон `F3`/`F4`.
#[cfg(feature = "gui")]
pub(crate) mod dialog;
