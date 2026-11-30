//! Окно Total Navigator: `tn-app`.
//!
//! Всё, что здесь есть, — запуск платформы, путь для первой панели и окно.
//! Поведение (клавиши, операции, диалоги) живёт в `tn-shell`, раскладка —
//! в `tn-ui`. Поэтому этот файл не покрыт тестами: в нём нечего проверять,
//! кроме того, что он собирается (`cargo check -p tn-app --features gui`).

// Паниковать в продакшене нельзя (I26). Тесты — можно: падение теста и есть его
// способ сказать «нет». Поэтому запрет снимается только для тестов.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::path::PathBuf;

use gpui_kit::prelude::*;
use gpui_kit::{WindowOptions, point, px, size};
use tn_shell::Shell;
use tn_ui::gui::NavigatorRoot;

/// `tn [путь]` — окно на этом каталоге. `--help` и `--version` говорят сами за себя.
const USAGE: &str = "\
Total Navigator — двухпанельный файловый менеджер.

    tn [путь]        открыть окно на каталоге (по умолчанию — текущий)
    tn --help        эта справка
    tn --version     версия

Привязки клавиш лежат в $TN_CONFIG_DIR/keys.conf, иначе в
$XDG_CONFIG_HOME/total-navigator/keys.conf, иначе в ~/.config/total-navigator/keys.conf.
Для агента есть текстовый протокол без окна: tn-tui (docs/HEADLESS.md).
";

fn main() {
    let argument = std::env::args().nth(1);
    match argument.as_deref() {
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return;
        }
        Some("--version" | "-V") => {
            println!("total-navigator {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => {}
    }

    let start = argument
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    let shell = match Shell::new_at(&start, &start) {
        Ok(shell) => shell,
        Err(error) => {
            eprintln!("tn: {}: {error}", start.display());
            std::process::exit(2);
        }
    };

    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            titlebar: Some(gpui_kit::TitlebarOptions {
                title: Some("Total Navigator".into()),
                ..Default::default()
            }),
            window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds {
                origin: point(px(80.), px(80.)),
                size: size(px(1180.), px(760.)),
            })),
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, move |_window, cx| {
            cx.new(|cx| NavigatorRoot::new(shell, cx))
        });
        if let Err(error) = opened {
            eprintln!("tn: не удалось открыть окно: {error}");
            cx.quit();
        }
    });
}
