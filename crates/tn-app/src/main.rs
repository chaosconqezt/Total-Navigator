//! Окно Total Navigator: `tn-app`.
//! Всё, что здесь есть, — запуск платформы, путь для первой панели и окно. Поведение (клавиши,
//! операции, диалоги) живёт в `tn-shell`, раскладка — в `tn-ui`. Поэтому файл не покрыт тестами:
//! проверять в нём нечего, кроме того, что он собирается (`cargo check -p tn-app --features gui`).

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

    // Системный буфер — шов `SystemClipboard`: без него «Копировать имена
    // в буфер» отвечает `no-clipboard`, а не молчит. `arboard` не паникует,
    // если графической сессии нет: отказ придёт на первой записи.
    let shell = match Shell::new_at(&start, &start) {
        Ok(shell) => shell.with_clipboard(Box::new(tn_platform::ArboardClipboard::default())),
        Err(error) => {
            eprintln!("tn: {}: {error}", start.display());
            std::process::exit(2);
        }
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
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
            window_min_size: Some(size(px(640.), px(420.))),
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            // Семейная тема ставится до первого кадра. `install` требует окно, поэтому это первое действие
            // замыкания, а не строка до `open_window`; `Overrides::default()` оставляет системный акцент и
            // поверхности, а `watch` ведёт тему за ОС без перезапуска.
            let overrides = gpui_kit_theme::Overrides::default();
            if let Err(error) = gpui_kit_theme::install(window, cx, &overrides) {
                eprintln!("tn: семейная тема не установлена: {error}");
            }
            if let Ok(documents) = gpui_kit_theme::embedded_documents() {
                // Подписка должна жить столько же, сколько окно: выроненная, она
                // молча перестаёт следовать за сменой светлой/тёмной темы ОС.
                std::mem::forget(gpui_kit_theme::watch(
                    gpui_kit_theme::ThemePreference::System,
                    documents,
                    overrides,
                    window,
                    cx,
                ));
            }
            cx.new(|cx| NavigatorRoot::new(shell, cx))
        });
        if let Ok((_, content)) = &opened
            && let Some(keys) = std::env::var_os("TN_AUTOKEY")
        {
            let content = content.clone();
            let keys: Vec<&'static str> = keys
                .to_string_lossy()
                .split(',')
                .map(|key| &*Box::leak(key.trim().to_string().into_boxed_str()))
                .collect();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                for key in keys {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(800))
                        .await;
                    cx.update(|app| {
                        eprintln!("tn: АВТОКЛАВИША {key}");
                        let keystroke = gpui_kit::Keystroke {
                            modifiers: Default::default(),
                            key: key.to_string(),
                            key_char: None,
                        };
                        content.update(app, |root, cx| {
                            let text = root.handle_press(&keystroke);
                            eprintln!(
                                "tn: разобрано как {text:?}, просмотр открыт: {}, правка открыта: {}",
                                root.shell().viewer().is_some(),
                                root.shell().editor().is_some()
                            );
                            cx.notify();
                        });
                    });
                }
            })
            .detach();
        }
        if let Err(error) = opened {
            eprintln!("tn: не удалось открыть окно: {error}");
            cx.quit();
        }
    });
}
