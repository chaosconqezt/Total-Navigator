//! Total Navigator, ядро: модели и правила без ввода-вывода и без GPUI.

// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod brackets;
pub mod check;
pub mod clipboard;
pub mod color;
pub mod command;
pub mod dialog;
pub mod edit;
pub mod entry;
pub mod filter;
pub mod help;
pub mod html;
pub mod highlight;
pub mod json;
pub mod indent;
pub mod key_config;
pub mod key_settings;
pub mod keys;
pub mod mask;
pub mod markdown;
pub mod menu;
pub mod pane;
pub mod pattern;
pub mod preview;
pub mod sort;
pub mod stats;
pub mod textwin;
pub mod tree;
pub mod units;
pub mod toml_check;
pub mod toolbar;
pub mod transform;
pub mod winmenu;

pub use command::Command;
pub use entry::{EntryKind, FileEntry};
pub use mask::MaskSet;
pub use pane::Pane;
pub use sort::{NameOrder, SortKey, SortSpec};
