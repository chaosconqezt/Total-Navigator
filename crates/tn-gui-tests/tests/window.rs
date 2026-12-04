//! То, что видно только в настоящем окне: попадание мыши, клавиши, колесо.
//!
//! Каждый тест здесь — уже случившийся баг на живой машине:
//!
//! * клик мышью по строке панели ничего не делал (меню при этом работало);
//! * `Tab` не переключал панели;
//! * колесо крутило список в обратную сторону.
//!
//! Окно поднимается headless (`TestAppContext`): та же раскладка, то же попадание
//! мыши и тот же разбор клавиш, но без дисплея и GPU. Поэтому тесты идут
//! отдельным пакетом и в обычный `cargo test` не входят.
//!
//! Позиции кликов считаются от размера окна, а не от «магических» пикселей:
//! тест не знает высоту строки меню и заголовка панели, поэтому проверяет то,
//! что должно быть верно при любой вёрстке — клик в список двигает курсор,
//! ниже по экрану — на строку ниже, и хотя бы несколько строк достижимы.

// Тест имеет право на `unwrap`: так он и говорит «нет».
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{
    AppContext as _, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent, Size,
    TestAppContext, VisualContext as _, VisualTestContext, point, px,
};
use tn_core::menu;
use tn_shell::{Outcome, Shell, Side};
use tn_ui::gui::NavigatorRoot;

type Root = gpui_kit::Entity<NavigatorRoot>;

/// Каталог с файлами: имена задают порядок сортировки.
fn fixture(name: &str, files: usize) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tn-gui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("фикстура");
    for index in 0..files {
        std::fs::write(dir.join(format!("file-{index:03}.txt")), b"x").expect("файл");
    }
    dir
}

/// Оболочка с уже прочитанным каталогом: тест не должен зависеть от скорости диска.
fn settled_shell(dir: &Path) -> Shell {
    let mut shell =
        Shell::new_at_with_keys(dir, dir, dir.join("keys.conf")).expect("оболочка на фикстуре");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while shell.has_pending_scans() && std::time::Instant::now() < deadline {
        shell.tick();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(!shell.has_pending_scans(), "каталог так и не прочитался");
    shell
}

/// Тема — глобальное состояние: без неё не разрешается ни один цвет.
fn init(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
}

fn size(cx: &mut VisualTestContext) -> Size<Pixels> {
    cx.update(|window, _| window.viewport_size())
}

/// Клик мышью: настоящий `mouse down` и `mouse up` в точку экрана, поэтому
/// попадание идёт через то же дерево hitbox, что и в живом окне.
fn click_at(cx: &mut VisualTestContext, x: f32, y: f32) {
    let position = point(px(x), px(y));
    cx.simulate_mouse_move(position, None, Modifiers::default());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
}

/// Прокрутить чтение каталогов так же, как это делает кадр окна: тест не должен
/// зависеть от того, успел ли рабочий поток между кадрами.
fn settle(cx: &mut VisualTestContext, root: &Root) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let more = cx.update(|_, app| root.update(app, |root, cx| {
            let more = root.drain();
            cx.notify();
            more
        }));
        if !more || std::time::Instant::now() > deadline {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn active(cx: &mut VisualTestContext, root: &Root) -> Side {
    cx.read(|app| root.read(app).shell().active())
}

/// Курсор панели номером с нуля — так его видит снимок.
fn cursor_row(cx: &mut VisualTestContext, root: &Root, side: Side) -> usize {
    cx.read(|app| {
        root.read(app)
            .shell()
            .snapshot(side)
            .rows
            .iter()
            .position(|row| row.cursor)
            .expect("в панели есть строка под курсором")
    })
}

fn scroll_of(cx: &mut VisualTestContext, root: &Root, side: Side) -> usize {
    cx.read(|app| root.read(app).shell().snapshot(side).scroll)
}

#[gpui_kit::test]
fn a_click_in_the_panel_moves_the_cursor_and_lower_means_a_lower_row(cx: &mut TestAppContext) {
    let dir = fixture("click", 30);
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    let size = size(cx);
    let x = f32::from(size.width) * 0.25;
    assert_eq!(cursor_row(cx, &root, Side::Left), 0, "до клика курсор на первой строке");

    // Проходим вниз по левой панели: каждая следующая точка — не выше предыдущей
    // по списку, и хотя бы три разные строки должны ловиться мышью.
    let mut reached = Vec::new();
    let mut y = 40.0;
    while y < f32::from(size.height) - 60.0 {
        click_at(cx, x, y);
        let row = cursor_row(cx, &root, Side::Left);
        if reached.last() != Some(&row) {
            reached.push(row);
        }
        y += 20.0;
    }

    assert!(
        reached.len() >= 10,
        "мышь должна попадать в строки списка, а попала только в {reached:?}"
    );
    // Шаг 20 пикселей — это одна строка: ниже по экрану строка ниже по списку,
    // и через две строки за один шаг перескочить нельзя.
    assert!(
        reached
            .windows(2)
            .all(|pair| pair[1] > pair[0] && pair[1] - pair[0] <= 2),
        "клик попадает в строку под мышью: {reached:?}"
    );
}

#[gpui_kit::test]
fn a_click_on_the_inactive_panel_activates_it_and_moves_its_cursor(cx: &mut TestAppContext) {
    let dir = fixture("click-right", 20);
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    assert_eq!(active(cx, &root), Side::Left);

    // Правая панель — правая четверть окна. Середина окна заведомо ниже шапки
    // вкладок/колонок: высота хрома теперь из токенов темы, а не прежние 190 px.
    let size = size(cx);
    click_at(cx, f32::from(size.width) * 0.75, f32::from(size.height) * 0.5);

    assert_eq!(active(cx, &root), Side::Right, "клик по панели её активирует");
    assert!(
        cursor_row(cx, &root, Side::Right) > 0,
        "и ставит курсор на строку под мышью, а не на первую"
    );
}

#[gpui_kit::test]
fn the_model_learns_the_window_size_before_it_draws(cx: &mut TestAppContext) {
    // Модель держала курсор в окне из 12 строк (это окно текстового экрана), а
    // окно рисовало 40 — на высоком окне курсор уезжал за нижний край. Теперь
    // число строк приходит из размера окна, и оно явно больше протокольных 12.
    let dir = fixture("rows", 60);
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();
    let rows = cx.read(|app| root.read(app).shell().window_rows());
    assert!(
        rows > 12,
        "окно выше текстового экрана: строк {rows}, а протокол показывает 12"
    );
    // И ровно столько строк считается окном прокрутки: уводим курсор в конец
    // списка и смотрим, где он оказался на экране. Если модель думает про своё
    // число строк, а окно рисует другое, курсор встанет на чужой строке — на
    // этом и уезжал за нижний край.
    for _ in 0..200 {
        cx.simulate_keystrokes("down");
    }
    cx.run_until_parked();
    let cursor = cursor_row(cx, &root, Side::Left);
    let scroll = scroll_of(cx, &root, Side::Left);
    assert_eq!(
        cursor - scroll,
        rows - 1,
        "курсор в конце списка ({cursor}) стоит на последней видимой строке окна из {rows} строк, прокрутка {scroll}"
    );
}

#[gpui_kit::test]
fn tab_switches_the_active_panel(cx: &mut TestAppContext) {
    // `Tab` был сломан на живой машине: `Root` из `gpui-base` вешает его на переход
    // фокуса, и событие не доходило до обработчика клавиш окна. Теперь `Tab` ловится
    // перехватом до привязок — и этот тест держит то, что видит человек.
    let dir = fixture("tab", 3);
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    assert_eq!(active(cx, &root), Side::Left);
    cx.simulate_keystrokes("tab");
    assert_eq!(active(cx, &root), Side::Right, "Tab — на другую панель");
    // Ровно одно переключение на нажатие: если клавишу разберут и перехват, и
    // обработчик `on_key_down`, панель вернётся назад и «Tab не работает».
    assert_eq!(
        cx.read(|app| root.read(app).tabs_intercepted()),
        1,
        "Tab пришёл перехватом до привязок, и только он его обработал"
    );
    cx.simulate_keystrokes("tab");
    assert_eq!(active(cx, &root), Side::Left, "и обратно");
    assert_eq!(cx.read(|app| root.read(app).tabs_intercepted()), 2);
}

#[gpui_kit::test]
fn the_wheel_moves_the_list_the_way_it_is_turned(cx: &mut TestAppContext) {
    // Строк больше, чем помещается: иначе прокручивать нечего.
    let dir = fixture("wheel", 200);
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();
    assert_eq!(scroll_of(cx, &root, Side::Left), 0);

    let size = size(cx);
    let position = point(px(f32::from(size.width) * 0.25), px(120.));

    // Колесо вниз приходит от платформы отрицательным (X11: кнопка 5 → `-3`).
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    });
    assert_eq!(
        scroll_of(cx, &root, Side::Left),
        3,
        "колесо вниз — список едет вниз, а не вверх"
    );

    // И обратно: колесо вверх возвращает окно к началу.
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 3.)),
        ..Default::default()
    });
    assert_eq!(scroll_of(cx, &root, Side::Left), 0, "колесо вверх — окно назад");
}

#[gpui_kit::test]
fn a_double_click_opens_the_folder_under_the_mouse(cx: &mut TestAppContext) {
    // Живая машина: двойной клик по папке ничего не открывал — в окне был только
    // одиночный клик, который двигает курсор.
    let dir = fixture("dbl", 5);
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    let size = size(cx);
    let x = f32::from(size.width) * 0.25;
    // Ищем точку, которая попадает в папку (`..` — строка 0, каталоги идут первыми).
    let mut hit_y = None;
    let mut y = 40.0;
    while y < f32::from(size.height) - 60.0 {
        click_at(cx, x, y);
        if cursor_row(cx, &root, Side::Left) == 1 {
            hit_y = Some(y);
            break;
        }
        y += 20.0;
    }
    let hit_y = hit_y.expect("строка каталога должна ловиться мышью");

    // Второй клик по той же строке — открыть.
    click_at(cx, x, hit_y);
    settle(cx, &root);

    let path = cx.read(|app| {
        root.read(app)
            .shell()
            .pane(Side::Left)
            .location()
            .to_path_buf()
    });
    assert_eq!(
        path.file_name().map(|name| name.to_string_lossy().to_string()),
        Some("sub".to_string()),
        "двойной клик входит в каталог, а не просто ставит курсор: {}",
        path.display()
    );
}

#[gpui_kit::test]
fn a_single_click_does_not_enter_the_folder(cx: &mut TestAppContext) {
    // Обратная сторона: один клик должен остаться «поставить курсор». Иначе
    // любое выделение мышью проваливалось бы внутрь каталога.
    let dir = fixture("single", 5);
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    let size = size(cx);
    let x = f32::from(size.width) * 0.25;
    let mut y = 40.0;
    while y < f32::from(size.height) - 60.0 {
        click_at(cx, x, y);
        if cursor_row(cx, &root, Side::Left) == 1 {
            break;
        }
        y += 20.0;
    }
    settle(cx, &root);
    let path = cx.read(|app| {
        root.read(app)
            .shell()
            .pane(Side::Left)
            .location()
            .to_path_buf()
    });
    assert_eq!(
        path, dir,
        "один клик остаётся на месте: {}",
        path.display()
    );
}

#[gpui_kit::test]
fn the_menu_bar_answers_a_click(cx: &mut TestAppContext) {
    // То, что работало и на живой машине. Тест держит это поведение, чтобы
    // правка панелей не сломала меню.
    let dir = fixture("menu", 3);
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();
    assert!(cx.read(|app| root.read(app).shell().menu().is_none()));

    // Строка меню — самый верх окна, первый раздел начинается слева.
    click_at(cx, 20.0, 10.0);

    assert!(
        cx.read(|app| root.read(app).shell().menu().is_some()),
        "клик по разделу меню открывает меню"
    );
}

#[gpui_kit::test]
fn the_help_menu_stands_at_the_right_edge(cx: &mut TestAppContext) {
    // Требование пользователя (round 56): «остальное всё по левому! только справка
    // справа». Клик у правого края полосы меню обязан попасть в «Справку»; если её
    // вернут в общий левый ряд, здесь откроется пустота и тест скажет «нет».
    let dir = fixture("menu-right", 2);
    init(cx);
    let (root, mut cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();
    let width = f32::from(size(&mut cx).width);

    // Полоса меню — самая верхняя строка окна: `y = 10` был верным и раньше.
    click_at(&mut cx, width - 20.0, 10.0);

    let opened = cx.read(|app| {
        root.read(app)
            .shell()
            .menu()
            .map(|state| menu::SECTIONS[state.section].id)
    });
    assert_eq!(opened, Some("help"), "у правого края стоит «Справка»");
}

#[gpui_kit::test]
fn the_mouse_moves_the_menu_selection(cx: &mut TestAppContext) {
    // Живая машина, round 57: «меню не двигается с ховером». Наведение обязано
    // ставить выбор на пункт, иначе мышью нечего выбрать, а клик кажется мёртвым.
    let dir = fixture("menu-hover", 2);
    init(cx);
    let (root, mut cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    // Меню открывается клавишей, как в жизни; дальше — только мышь.
    cx.simulate_keystrokes("f9");
    cx.run_until_parked();
    let open = cx.read(|app| root.read(app).shell().menu().map(|state| (state.section, state.item)));
    assert_eq!(open, Some((0, 0)), "меню открылось на первом пункте");

    // Ведём мышь вниз по полосе пунктов: где-то выбор обязан сдвинуться.
    let height = f32::from(size(&mut cx).height);
    let mut moved = None;
    let mut y = 30.0;
    while y < height - 240.0 {
        cx.simulate_mouse_move(point(px(40.), px(y)), None, Modifiers::default());
        cx.run_until_parked();
        let item = cx.read(|app| root.read(app).shell().menu().map(|state| state.item));
        if let Some(item) = item
            && item != 0
        {
            moved = Some((y, item));
            break;
        }
        y += 4.0;
    }
    let (y, item) = moved.expect("наведение на пункт ставит на него выбор");
    assert!(item > 0, "выбор ушёл с первого пункта на {item} (y = {y})");
}

#[gpui_kit::test]
fn hovering_the_menu_bar_switches_the_open_section(cx: &mut TestAppContext) {
    // То же требование с другой стороны: открытое меню ходит за мышью по разделам.
    let dir = fixture("menu-bar-hover", 2);
    init(cx);
    let (root, mut cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    click_at(&mut cx, 20.0, 10.0);
    cx.run_until_parked();
    assert_eq!(
        cx.read(|app| root.read(app).shell().menu().map(|state| state.section)),
        Some(0),
        "клик по первому разделу открыл «Файлы»"
    );

    let width = f32::from(size(&mut cx).width);
    let mut switched = None;
    let mut x = 60.0;
    while x < width - 40.0 {
        cx.simulate_mouse_move(point(px(x), px(10.)), None, Modifiers::default());
        cx.run_until_parked();
        let section = cx.read(|app| root.read(app).shell().menu().map(|state| state.section));
        if let Some(section) = section
            && section != 0
        {
            switched = Some((x, section));
            break;
        }
        x += 4.0;
    }
    let (x, section) = switched.expect("наведение на раздел переключает открытое меню");
    assert!(section > 0, "меню перешло на раздел {section} (x = {x})");
}

#[gpui_kit::test]
fn f3_opens_the_viewer_and_escape_returns_to_the_panels(cx: &mut TestAppContext) {
    // Приёмка `F3` на живой машине: клавиша доходит до модели, файл показывается,
    // стрелки листают файл, `Esc` возвращает к панелям — и всё это через то же
    // окно, а не через отдельную копию логики.
    let dir = fixture("viewer", 2);
    // Файл длиннее окна просмотра: иначе прокрутка честно не двигается и тест
    // проверял бы не то.
    // Строк заведомо больше, чем влезает в любое окно (окно теста высокое).
    let text: String = (1..=600).map(|n| format!("line {n}\n")).collect();
    std::fs::write(dir.join("file-000.txt"), text.as_bytes()).expect("файл");
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    // Курсор на первом файле: `..` — строка 0, `file-000.txt` — строка 1.
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert_eq!(cursor_row(cx, &root, Side::Left), 1, "курсор на файле");

    cx.simulate_keystrokes("f3");
    cx.run_until_parked();
    let shown = cx.read(|app| {
        let view = root.read(app);
        view.shell()
            .viewer()
            .map(|viewer| (viewer.line_count(), viewer.path().to_path_buf()))
    });
    assert_eq!(
        shown,
        Some((600, dir.join("file-000.txt"))),
        "F3 в окне открывает просмотр файла под курсором"
    );
    assert_eq!(cx.windows().len(), 2, "просмотр — отдельное окно");

    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    let scroll = cx.read(|app| root.read(app).shell().viewer().map(|viewer| viewer.scroll()));
    assert_eq!(scroll, Some(1), "стрелка листает файл, а не панель");

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.read(|app| root.read(app).shell().viewer().is_none()),
        "Esc закрывает просмотр"
    );
}

#[gpui_kit::test]
fn a_markdown_viewer_renders_and_switches_to_the_source(cx: &mut TestAppContext) {
    // `.md` в живом окне идёт через `TextView::markdown`, а `Ctrl+Shift+M`
    // возвращает исходник. Тест ловит две вещи, которые видны только в окне:
    // рендер не падает без слоя выделения и клавиша доходит до модели.
    let dir = fixture("viewer-md", 1);
    std::fs::write(dir.join("readme.md"), b"# Title\n\nplain **text**\n").expect("файл");
    init(cx);
    let mut shell = settled_shell(&dir);
    assert_eq!(
        shell.open_view_path(&dir.join("readme.md")),
        Outcome::Done,
        "просмотр открыт моделью"
    );
    assert!(shell.viewer_has_markup(), "`.md` размечен");
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(shell, cx));
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2, "просмотр — отдельное окно");

    cx.simulate_keystrokes("ctrl-shift-m");
    cx.run_until_parked();
    assert!(
        cx.read(|app| root.read(app).shell().viewer_raw_enabled()),
        "Ctrl+Shift+M включает исходник"
    );
    cx.simulate_keystrokes("ctrl-shift-m");
    cx.run_until_parked();
    assert!(
        !cx.read(|app| root.read(app).shell().viewer_raw_enabled()),
        "повторное нажатие возвращает рендер"
    );
}

#[gpui_kit::test]
fn f4_opens_the_editor_and_f2_writes_the_file_back(cx: &mut TestAppContext) {
    // Приёмка `F4` на живой машине: клавиша открывает редактор, набранный символ
    // доходит до файла, `F2` пишет его на диск, `Esc` возвращает к панелям.
    // Проверяется именно диск: «показали заголовок» ничего не доказывает.
    let dir = fixture("editor", 2);
    let file = dir.join("file-000.txt");
    std::fs::write(&file, b"one two\nthree\n").expect("файл");
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    let opened = cx.read(|app| {
        root.read(app)
            .shell()
            .editor()
            .map(|editor| (editor.path().to_path_buf(), editor.cursor()))
    });
    assert_eq!(
        opened,
        Some((file.clone(), (0, 0))),
        "F4 в окне открывает редактор файла под курсором"
    );
    assert_eq!(cx.windows().len(), 2, "правка — отдельное окно");

    cx.simulate_keystrokes("a");
    cx.run_until_parked();
    let typed = cx.read(|app| {
        root.read(app)
            .shell()
            .editor()
            .map(|editor| {
                (
                    editor.buffer().line(0).unwrap_or_default().to_string(),
                    editor.is_dirty(),
                )
            })
    });
    assert_eq!(
        typed,
        Some((String::from("aone two"), true)),
        "набранный символ попадает в буфер, а не в панель"
    );

    cx.simulate_keystrokes("f2");
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&file).expect("файл на диске"),
        "aone two\nthree\n",
        "F2 записывает набранное в тот же файл"
    );

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.read(|app| root.read(app).shell().editor().is_none()),
        "Esc закрывает сохранённый редактор"
    );
}

#[gpui_kit::test]
fn the_editor_wheel_scrolls_the_window_and_ctrl_wheel_changes_the_zoom(cx: &mut TestAppContext) {
    // Колесо в `F4` — не украшение: оно листает буфер, а `Ctrl+колесо` меняет
    // кегль тем же шагом, что в `F3`. Раньше обработчика не было вовсе.
    let dir = fixture("editor-wheel", 1);
    let file = dir.join("file-000.txt");
    let text = (1..=80)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&file, text).expect("файл");
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();
    let main_window = cx.window_handle();

    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    let editor_window = cx
        .windows()
        .into_iter()
        .find(|handle| *handle != main_window)
        .expect("отдельное окно правки");
    let position = point(px(200.), px(120.));

    cx.update_window(editor_window, |_, window, cx| {
        window.dispatch_event(
            gpui_kit::PlatformInput::Scroll(ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., -3.)),
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("колесо в окне правки");
    cx.run_until_parked();
    assert_eq!(
        cx.read(|app| root.read(app).shell().editor_window_top()),
        3,
        "колесо вниз на три строки двигает окно"
    );

    let before = cx.read(|app| {
        root.read(app)
            .shell()
            .text_capacity(tn_core::winmenu::WindowKind::Editor)
    });
    cx.update_window(editor_window, |_, window, cx| {
        window.dispatch_event(
            gpui_kit::PlatformInput::Scroll(ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., 3.)),
                modifiers: Modifiers {
                    control: true,
                    ..Default::default()
                },
                ..Default::default()
            }),
            cx,
        );
    })
    .expect("Ctrl+колесо в окне правки");
    cx.run_until_parked();
    let after = cx.read(|app| {
        root.read(app)
            .shell()
            .text_capacity(tn_core::winmenu::WindowKind::Editor)
    });
    assert!(
        after < before,
        "Ctrl+колесо увеличивает кегль: строк было {before}, стало {after}"
    );
}

#[gpui_kit::test]
fn ctrl_b_reaches_the_window_and_the_summary_follows_the_branch(cx: &mut TestAppContext) {
    // Ветка — клавиша, а не пункт протокола: окно обязано довести `Ctrl+B` до
    // оболочки, и сводка под панелью обязана считать то же, что видно.
    let dir = fixture("branch", 2);
    std::fs::create_dir_all(dir.join("sub")).expect("подкаталог");
    std::fs::write(dir.join("sub/inner.txt"), b"x").expect("файл");
    init(cx);
    let (root, mut cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    let before = cx.read(|app| root.read(app).shell().pane_summary(Side::Left));
    assert!(before.contains("файлов: 0 из 2"), "сводка до ветки: {before}");

    cx.simulate_keystrokes("ctrl-b");
    settle(&mut cx, &root);
    cx.run_until_parked();

    let (branch, after) = cx.read(|app| {
        let shell = root.read(app).shell();
        (shell.branch(Side::Left), shell.pane_summary(Side::Left))
    });
    assert!(branch, "окно довело Ctrl+B до оболочки");
    assert!(
        after.contains("файлов: 0 из 3"),
        "ветка добавила вложенный файл в счёт: {after}"
    );
}

#[gpui_kit::test]
fn ctrl_f1_makes_the_panel_brief_and_the_rows_lose_their_columns(cx: &mut TestAppContext) {
    // Краткий вид — клавиша и модель, а не настройка окна: окно обязано довести
    // `Ctrl+F1` до оболочки, режим — попасть в снимок панели, а вьюха — знать,
    // что колонок размера и даты нет.
    let dir = fixture("brief", 2);
    init(cx);
    let (root, mut cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    let before = cx.read(|app| {
        let shell = root.read(app).shell();
        shell.pane(Side::Left).view().id()
    });
    assert_eq!(before, "detailed", "по умолчанию вид подробный");

    cx.simulate_keystrokes("ctrl-f1");
    settle(&mut cx, &root);
    cx.run_until_parked();

    let (mode, brief, marked_only) = cx.read(|app| {
        let shell = root.read(app).shell();
        let snapshot = shell.snapshot(Side::Left);
        let model = tn_ui::view::pane_of(&snapshot);
        (snapshot.view.id(), model.brief, model.marked_only)
    });
    assert_eq!(mode, "brief", "окно довело Ctrl+F1 до оболочки");
    assert!(brief, "режим дошёл до вида");
    assert!(!marked_only, "фильтр отметок выключен по умолчанию");
}

#[gpui_kit::test]
fn the_editor_palette_opens_the_color_dialog_on_click(cx: &mut TestAppContext) {
    // Палитра HEX-цветов — полоса справа от текста: клик по цвету открывает
    // диалог замены. Без переноса палитры кликать было некуда.
    let dir = std::env::temp_dir().join(format!("tn-gui-palette-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("фикстура");
    std::fs::write(
        dir.join("style.css"),
        b"a { color: #FF0000; }\nb { color: #FF0000; }\n",
    )
    .expect("файл");

    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    let main_window = cx.window_handle();
    // Первый файл каталога — под курсором после `down` (первая строка — `..`).
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();
    let open = cx.read(|app| root.read(app).shell().editor().is_some());
    assert!(open, "редактор открылся на style.css");

    // `F4` теперь отдельное окно: палитра живёт в нём, а не в главном.
    let editor_window = cx
        .windows()
        .into_iter()
        .find(|handle| *handle != main_window)
        .expect("отдельное окно правки");
    cx.update_window(editor_window, |_, window, cx| {
        window.render_frame(cx);
        // Палитра прижата к правому краю под шапкой (36 px), полосой меню (22 px) и тулбаром (40 px).
        let position = point(px(f32::from(window.viewport_size().width) - 70.0), px(108.0));
        window.pointer_down(position, MouseButton::Left, cx);
        window.pointer_up(position, MouseButton::Left, cx);
    })
    .expect("клик в окне правки");
    cx.run_until_parked();
    let opened = cx.read(|app| {
        root.read(app)
            .shell()
            .dialog()
            .map(|dialog| dialog.context.clone())
    });
    assert_eq!(
        opened.flatten().as_deref(),
        Some("#FF0000"),
        "клик по цвету открывает диалог замены именно этого цвета"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn the_viewer_menu_is_a_dropdown_with_hover_and_help_on_the_right(cx: &mut TestAppContext) {
    // Живая машина: «у вьюера не меню, просто подписи в топ-баре одной строкой.
    // Меню должно быть как в TN, один компонент на весь проект». Проверяем на
    // настоящем окне просмотра: по умолчанию раскрывашка закрыта, клик по полосе
    // разделов раскрывает её, «Справка» стоит у правого края, наведение по полосе
    // переключает раздел, наведение в раскрывашке двигает выбор, а `Esc` закрывает
    // меню, оставляя сам просмотр открытым.
    let dir = fixture("viewer-dropdown", 2);
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    let main_window = cx.window_handle();
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("f3");
    cx.run_until_parked();

    let kind = tn_core::winmenu::WindowKind::Viewer;
    assert!(
        !cx.read(|app| root.read(app).shell().window_menu_is_open(kind)),
        "при открытии F3 раскрывашка свёрнута"
    );

    let viewer_window = cx
        .windows()
        .into_iter()
        .find(|handle| *handle != main_window)
        .expect("отдельное окно просмотра");

    // Полоса разделов стоит сразу под шапкой (26 px + 11 px = 37 px); у правого
    // края, как и в главном окне, прижата «Справка».
    let width = cx
        .update_window(viewer_window, |_, window, cx| {
            window.render_frame(cx);
            let w = f32::from(window.viewport_size().width);
            let help_pos = point(px(w - 24.0), px(37.0));
            window.pointer_down(help_pos, MouseButton::Left, cx);
            window.pointer_up(help_pos, MouseButton::Left, cx);
            w
        })
        .expect("клик по Справке в окне просмотра");
    cx.run_until_parked();

    let opened_id = cx.read(|app| {
        let shell = root.read(app).shell();
        shell
            .window_menu_is_open(kind)
            .then(|| tn_core::winmenu::menus(kind)[shell.window_menu_section(kind)].id)
    });
    assert_eq!(opened_id, Some("help"), "у правого края полосы стоит «Справка»");

    // Клик по первому разделу («Файл») и ведение мыши вправо по полосе разделов:
    // открытый раздел обязан переключиться, как в меню панелей.
    cx.update_window(viewer_window, |_, window, cx| {
        window.render_frame(cx);
        let first = point(px(20.0), px(37.0));
        window.pointer_down(first, MouseButton::Left, cx);
        window.pointer_up(first, MouseButton::Left, cx);
    })
    .expect("клик по Файл");
    cx.run_until_parked();
    assert_eq!(
        cx.read(|app| root.read(app).shell().window_menu_section(kind)),
        0,
        "открылся первый раздел («Файл»)"
    );

    let mut switched = None;
    let mut x = 60.0;
    while x < width - 80.0 {
        cx.update_window(viewer_window, |_, window, cx| {
            window.render_frame(cx);
            window.pointer_move(point(px(x), px(37.0)), None, cx);
        })
        .expect("наведение по полосе разделов");
        cx.run_until_parked();
        let section = cx.read(|app| root.read(app).shell().window_menu_section(kind));
        if section != 0 {
            switched = Some(section);
            break;
        }
        x += 8.0;
    }
    assert!(switched.is_some(), "открытое меню ходит за мышью по полосе разделов");

    // Ведём мышь вниз по раскрывашке: выбор встаёт на выбираемый пункт.
    let mut hovered_item = None;
    let mut y = 56.0;
    while y < 220.0 {
        cx.update_window(viewer_window, |_, window, cx| {
            window.render_frame(cx);
            window.pointer_move(point(px(x + 12.0), px(y)), None, cx);
        })
        .expect("наведение в раскрывашке");
        cx.run_until_parked();
        let item = cx.read(|app| root.read(app).shell().window_menu_item(kind));
        if item.is_some() {
            hovered_item = item;
            break;
        }
        y += 8.0;
    }
    assert!(hovered_item.is_some(), "наведение в раскрывашке ставит выбор на строку");

    // `Esc` сворачивает раскрывашку, а само окно просмотра остаётся открытым.
    cx.update_window(viewer_window, |_, window, cx| {
        window.press("escape", cx);
    })
    .expect("Esc в окне просмотра");
    cx.run_until_parked();
    let (menu_open, viewer_open) = cx.read(|app| {
        let shell = root.read(app).shell();
        (shell.window_menu_is_open(kind), shell.viewer().is_some())
    });
    assert!(!menu_open, "Esc сворачивает раскрывашку меню окна");
    assert!(viewer_open, "сам просмотр при этом остаётся открытым");
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn ctrl_shift_f1_toggles_thumbnails_from_the_window(cx: &mut TestAppContext) {
    // Живая машина: `Ctrl+Shift+F1` не переключал активную панель в эскизы.
    // Клавиша должна дойти до оболочки тем же путём, что в протоколе.
    let dir = fixture("thumbs-key", 2);
    init(cx);
    let (root, mut cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    let before = cx.read(|app| root.read(app).shell().pane(Side::Left).view().id());
    assert_eq!(before, "detailed", "по умолчанию вид подробный");

    cx.simulate_keystrokes("ctrl-shift-f1");
    settle(&mut cx, &root);
    cx.run_until_parked();
    let mode = cx.read(|app| root.read(app).shell().pane(Side::Left).view().id());
    assert_eq!(mode, "thumbnails", "окно довело Ctrl+Shift+F1 до оболочки");

    cx.simulate_keystrokes("ctrl-shift-f1");
    settle(&mut cx, &root);
    cx.run_until_parked();
    let mode = cx.read(|app| root.read(app).shell().pane(Side::Left).view().id());
    assert_eq!(mode, "detailed", "повторное нажатие возвращает подробный вид");
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn ctrl_shift_f1_loads_a_thumbnail_in_the_window(cx: &mut TestAppContext) {
    // Не только режим: после `Ctrl+Shift+F1` миниатюра должна доехать из
    // очереди задач до снимка панели, иначе строка остаётся значком.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x14, 0x08, 0x02, 0x00, 0x00,
        0x00, 0x70, 0x24, 0xE8, 0xEC, 0x00, 0x00, 0x00, 0x3A, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9C, 0xED, 0xCD, 0xB1, 0x11, 0x00, 0x20, 0x0C, 0xC3, 0x40, 0xE3, 0x82, 0x21, 0x33,
        0x31, 0x63, 0x51, 0x87, 0x01, 0x94, 0x02, 0xEB, 0xD4, 0xFF, 0x52, 0x9D, 0x2D, 0xF1,
        0x5B, 0x43, 0x39, 0x30, 0x95, 0x31, 0xE9, 0x29, 0x30, 0x96, 0x39, 0xAA, 0x17, 0x18,
        0xCB, 0x1C, 0xD5, 0x0B, 0x8C, 0x65, 0x8E, 0xD2, 0xE7, 0xF0, 0x05, 0xE6, 0x43, 0x02,
        0x34, 0x94, 0x4A, 0x62, 0x35, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
        0x42, 0x60, 0x82,
    ];
    let dir = fixture("thumbs-picture", 0);
    std::fs::write(dir.join("picture.png"), PNG).expect("картинка");
    init(cx);
    let (root, mut cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("ctrl-shift-f1");
    settle(&mut cx, &root);
    cx.run_until_parked();

    let thumb = cx.read(|app| {
        root.read(app)
            .shell()
            .snapshot(Side::Left)
            .rows
            .iter()
            .find(|row| row.name == "picture.png")
            .and_then(|row| row.thumb.clone())
    });
    assert!(thumb.is_some(), "миниатюра посчитана: {thumb:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn ctrl_q_opens_quick_view_in_the_inactive_pane(cx: &mut TestAppContext) {
    let dir = fixture("quick-pane", 2);
    init(cx);
    let (root, mut cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("ctrl-q");
    settle(&mut cx, &root);
    cx.run_until_parked();

    let (on, active, quick_pane) = cx.read(|app| {
        let root = root.read(app);
        let shell = root.shell();
        (shell.quick_is_on(), shell.active(), root.quick_pane())
    });
    assert!(on, "окно довело Ctrl+Q до оболочки");
    assert_eq!(
        quick_pane,
        Some(active.other()),
        "быстрый просмотр идёт в неактивную панель, а не третьей колонкой"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui_kit::test]
fn ctrl_z_in_the_window_takes_the_typing_back_and_ctrl_y_returns_it(cx: &mut TestAppContext) {
    // `FM-59`, дыра 3: отмена была проверена в `tn-shell` и в протоколе, но **не в окне**.
    // «Отмена всегда» (`UI.md`) держалась на пути, которого никто не нажимал руками:
    // клавиша могла уйти в панель, а набранное — остаться. Здесь нажимают по-настоящему.
    let dir = fixture("undo", 2);
    let file = dir.join("file-000.txt");
    std::fs::write(&file, b"abc\n").expect("файл");
    init(cx);
    let (root, cx) = cx.add_window_view(|_, cx| NavigatorRoot::new(settled_shell(&dir), cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    cx.simulate_keystrokes("f4");
    cx.run_until_parked();

    // Строка буфера правки — то, что человек видит в окне; `None` — окно закрылось.
    let line = |cx: &mut VisualTestContext| -> Option<String> {
        cx.read(|app| {
            root.read(app)
                .shell()
                .editor()
                .map(|editor| editor.buffer().line(0).unwrap_or_default().to_string())
        })
    };

    cx.simulate_keystrokes("x");
    cx.simulate_keystrokes("y");
    cx.run_until_parked();
    assert_eq!(line(cx).as_deref(), Some("yxabc"), "набранное доходит до буфера правки");

    // `Ctrl+Z` — последний шаг назад, не весь набор: отмена идёт по шагам.
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(
        line(cx).as_deref(),
        Some("xabc"),
        "`Ctrl+Z` в окне снимает последний набранный знак"
    );
    assert!(
        cx.read(|app| root.read(app).shell().editor().is_some_and(|editor| editor.is_dirty())),
        "после отмены буфер всё ещё отличается от файла — окно не закрылось, правка жива"
    );

    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(line(cx).as_deref(), Some("abc"), "второй `Ctrl+Z` возвращает строку целиком");

    // `Ctrl+Y` — вперёд по той же стопке: отменённое возвращается, а не теряется.
    cx.simulate_keystrokes("ctrl-y");
    cx.run_until_parked();
    assert_eq!(line(cx).as_deref(), Some("xabc"), "`Ctrl+Y` в окне возвращает отменённый знак");

    // И до диска это не доходит само: отмена — про буфер, запись — по `F2`.
    assert_eq!(
        std::fs::read_to_string(&file).expect("файл на диске"),
        "abc\n",
        "отмена в окне не пишет файл молча"
    );
}
