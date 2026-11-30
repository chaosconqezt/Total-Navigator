//! Total Navigator, ядро: модели и правила без ввода-вывода и без GPUI.

// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod command;
pub mod dialog;
pub mod entry;
pub mod filter;
pub mod key_config;
pub mod key_settings;
pub mod keys;
pub mod mask;
pub mod menu;
pub mod pane;
pub mod sort;

pub use command::Command;
pub use entry::{EntryKind, FileEntry};
pub use mask::MaskSet;
pub use pane::Pane;
pub use sort::{NameOrder, SortKey, SortSpec};
