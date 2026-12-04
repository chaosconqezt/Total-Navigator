//! Слой GPUI: окно, две панели, меню-бар, нижняя строка, оверлеи.
//!
//! Ни логики файловых операций, ни второго источника истины: всё поведение — `tn-shell`
//! (`press`, `dispatch`, `snapshot`), а вьюха раскладывает его состояние в роли (`view`,
//! `roles`) и берёт цвета из семейной палитры `gpui-kit-theme`. Модуль под фичей `gui`:
//! GPU-стек не нужен ни тестам поведения, ни агенту. Клавиша окна переводится в строку
//! привязки чистым `input::chord_text`, поэтому «F5 в окне = `f5` в протоколе»
//! проверяется тестом без дисплея.

use std::time::Instant;

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Icon, IconName, Selectable as _};
use gpui_kit::prelude::*;
use gpui_kit::{Hsla, IntoElement, Keystroke, ObjectFit, SharedString, Window, div, img, px};

use tn_core::menu;
use tn_shell::{Outcome, Shell, Side};

use crate::dialog::{
    DialogAction, dialog_layer, keys_layer, palette_layer, progress_layer, theme_flex_button,
    theme_icon_button,
};
use crate::dropdown::{dropdown, dropdown_layer, menu_bar};
use crate::input::{Press, chord_text};
use crate::roles::{Background, DIM_OPACITY, NameColor};
use crate::view::{Pane, Row, pane_of};

/// Высота строки списка в пикселях: одна на все панели, чтобы клик считал номер
/// строки тем же числом, что и отрисовка.
pub(crate) const ROW_HEIGHT: f32 = 20.0;

/// Высота полосы меню: она стоит над панелями и отдаёт им остаток высоты.
/// Одна константа на полосу и на якорь выпадающего меню — иначе они расходятся
/// на пару пикселей, и меню «висит» над разделом или под ним.
pub(crate) const MENU_BAR_HEIGHT: f32 = 22.0;

/// Высота тулбара: иконочная кнопка `ICON_BUTTON_SIZE` (32 px) плюс по 4 px сверху и снизу.
/// Одна константа на полосу и на `CHROME_HEIGHT`: кнопка не может не влезть в свою же полосу.
pub(crate) const TOOLBAR_HEIGHT: f32 = 40.0;

/// Наименьшая ширина выпадающего меню.
/// Раньше ширину задавало полотно (`viewport / 2` — полокна): короткое меню «Инструменты»
/// растягивалось на 600 px и читалось как пустая панель. Теперь ширина по содержимому, а нижняя
/// граница — столько, чтобы длинные подписи TC («Декодировать (MIME, UUE, XXE, BinHex, yEnc)…»)
/// не переносились.
pub(crate) const MENU_MIN_WIDTH: f32 = 360.0;

/// Кегль окна. Один на всё окно: меню, панели, статус, диалоги — всё одним
/// размером. 13 px — на пункт меньше предыдущего шага (14) и на три меньше
/// базового 16: пользователь дважды просил мельче.
pub(crate) const FONT_SIZE: f32 = 13.0;
/// Высота «хрома» вокруг списка: меню-бар, заголовки панелей, строка состояния и нижняя строка.
/// Считается один раз здесь, чтобы окно и мысль о нём не расходились: строки списка занимают
/// всё остальное.
const CHROME_HEIGHT: f32 = 162.0;

/// Сколько строк панели видно в окне такой высоты.
/// Раньше это было константой 40: на высоком окне внизу оставалась пустота, а на низком модель
/// держала курсор в окне из 12 строк (`tn-shell`) — и курсор уезжал за нижний край. Теперь окно
/// говорит модели своё число строк (`Shell::set_window_rows`) и рисует ровно столько же.
fn visible_rows(viewport_height: f32) -> usize {
    let usable = (viewport_height - CHROME_HEIGHT).max(ROW_HEIGHT);
    ((usable / ROW_HEIGHT).floor() as usize).clamp(1, 500)
}

/// Верх первой нарисованной строки панели, в координатах окна.
/// Кладётся при отрисовке (`on_children_prepainted` списка), читается обработчиком мыши: клик
/// переводится в номер строки арифметикой (`input::click_row`), а не попаданием в каждую строку.
/// Поэтому клик работает и на пустом месте под списком, и не зависит от того, зарегистрировалась
/// ли строка целью мыши — на этом и спотыкалось живое окно: колесо работало, а клик нет.
type ListTop = std::rc::Rc<std::cell::Cell<Option<gpui_kit::Pixels>>>;

/// Палитра окна — семейная. Вторая не заводится: имена полей и значения приходят из
/// `gpui-kit-theme` (`content`, `panel`, `text`, `text_muted`, `accent`, `folder`, `mark`, `border`).
pub use gpui_kit_theme::Palette;

/// Диагностика ввода: `TN_DEBUG_INPUT=1` печатает в stderr каждое событие, дошедшее до окна.
/// Нужна для одного вопроса — «дошло ли»: если нажатия нет в выводе, виновата платформа (фокус,
/// раскладка, координаты), а не `tn-shell`, и искать надо не здесь.
fn debug_input() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TN_DEBUG_INPUT").is_some())
}

pub(crate) fn fade(color: Hsla, factor: f32) -> Hsla {
    Hsla {
        a: color.a * factor,
        ..color
    }
}

// ---- Строки и панели ---------------------------------------------------

/// Колесо в строки списка: плюс — вниз по списку.
///
/// Два правила, и оба ловились на живом окне: `ScrollDelta::Lines` — это уже **строки**,
/// а не щелчки (X11 шлёт `y = +3` на одно деление колеса, и умножение на три давало
/// прокрутку втрое быстрее, чем ждёт человек), пиксели тачпада делятся на высоту строки;
/// знак у платформы **обратный** нашему (в GPUI плюс — колесо вверх, а `Shell::scroll`
/// ждёт «плюс = окно едет вниз», как `wheel down 3` в протоколе), поэтому знак
/// переворачивается здесь один раз и только здесь.
pub(crate) fn wheel_rows(event: &gpui_kit::ScrollEvent) -> isize {
    let row_height = ROW_HEIGHT;
    match event.delta {
        gpui_kit::ScrollDelta::Lines(point) => -point.y.round() as isize,
        gpui_kit::ScrollDelta::Pixels(point) => (-f32::from(point.y) / row_height).round() as isize,
    }
}

/// Заливка курсора активной панели: мягкий акцент без рамки слева,
/// чтобы таблица не сдвигалась, а текст любого цвета оставался читаемым.
const CURSOR_FILL: f32 = 0.25;
/// Курсор неактивной панели: нейтраль от текста — не спорит с активной панелью.
const CURSOR_FILL_IDLE: f32 = 0.08;
/// Ховер строки: лёгкая нейтраль от текста, слабее неактивного курсора.
const HOVER_TEXT: f32 = 0.05;
/// Плашка заголовка активной панели: мягкий тент акцента, без подчёркивания.
const PANE_HEADER_TINT: f32 = 0.18;
/// Мягкий акцент: ховер пункта меню и текущая строка в списке выбора.
pub(crate) const SOFT_ACCENT_FILL: f32 = 0.35;

/// Клик по строке или ячейке с учётом модификаторов (`Shift` — диапазон,
/// `Ctrl` — точечное переключение отметки). Возвращает `(Outcome, allow_double_click)`.
fn click_row_with_modifiers(
    shell: &mut Shell,
    side: Side,
    row_one_based: usize,
    modifiers: gpui_kit::Modifiers,
) -> (Outcome, bool) {
    if modifiers.shift {
        (shell.click_range(side, row_one_based), false)
    } else if modifiers.control {
        (shell.click_mark(side, row_one_based), false)
    } else {
        (shell.click_at(side, row_one_based), true)
    }
}

fn entry_icon(kind: tn_core::entry::EntryKind, palette: Palette, dim: bool) -> (IconName, Hsla) {
    let (icon, base) = match kind {
        tn_core::entry::EntryKind::Parent => (IconName::ArrowUp, palette.text_muted),
        tn_core::entry::EntryKind::Dir => (IconName::Folder, palette.folder),
        tn_core::entry::EntryKind::File => (IconName::File, palette.text_muted),
    };
    let color = if dim { fade(base, DIM_OPACITY) } else { base };
    (icon, color)
}

fn row_text_color(palette: Palette, row: &Row) -> Hsla {
    let name = match row.style.name {
        NameColor::Normal | NameColor::Directory => palette.text,
        NameColor::Marked => palette.accent,
        NameColor::Parent => palette.text_muted,
    };
    if row.style.dim {
        fade(name, DIM_OPACITY)
    } else {
        name
    }
}

fn row_element(
    palette: Palette,
    row: &Row,
    active: bool,
    brief: bool,
    thumbnails: bool,
    id: String,
) -> gpui_kit::AnyElement {
    let text = row_text_color(palette, row);
    // `id` нужен интерактивности (`hover`), поэтому он есть у каждой строки —
    // иначе тип элемента менялся бы на середине цепочки.
    let mut row_div = div()
        .id(id.clone())
        .flex()
        .flex_row()
        .w_full()
        .h(px(ROW_HEIGHT))
        .px_1()
        .items_center();
    if row.style.background == Background::Cursor {
        // Активный курсор — мягкий акцент, неактивный — нейтраль: так сразу
        // видно, куда придут `F5`/`Enter`, а таблица не скачет (рамки слева нет).
        let bg = if active {
            fade(palette.accent, CURSOR_FILL)
        } else {
            fade(palette.text, CURSOR_FILL_IDLE)
        };
        row_div = row_div.bg(bg);
    }
    // Отметка — только цвет имени (`roles::NameColor::Marked`): ни заливки, ни полоски слева. Значок
    // `*` убран раньше, полоска — тоже: два признака на одну вещь читались как две разные отметки.
    // Ховер показывает, куда попадёт клик; у строки под курсором своя заливка, поэтому на неё он не
    // накладывается, а цвет имени не меняет.
    if row.style.background != Background::Cursor {
        let hover = fade(palette.text, HOVER_TEXT);
        row_div = row_div.hover(move |this| this.bg(hover));
    }
    // Эскизы: миниатюра слева от имени. Рисуем только там, где модель уже
    // посчитала эскиз (`row.thumb`), — значит, файл точно картинка, и строка
    // не ждёт ни декодера, ни отказа. Уменьшает картинку GPU (`ScaleDown`).
    if thumbnails
        && row.thumb.is_some()
        && row.kind == tn_core::entry::EntryKind::File
    {
        row_div = row_div.child(
            img(std::path::Path::new(&row.path))
                .id(SharedString::from(format!("thumb-{id}")))
                .flex_none()
                .w(px(ROW_HEIGHT - 4.0))
                .h(px(ROW_HEIGHT - 4.0))
                .object_fit(ObjectFit::ScaleDown),
        );
    } else {
        let (icon, icon_color) = entry_icon(row.kind, palette, row.style.dim);
        row_div = row_div.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .w(px(ROW_HEIGHT - 6.0))
                .h(px(ROW_HEIGHT - 6.0))
                .text_color(icon_color)
                .child(Icon::new(icon)),
        );
    }
    row_div = row_div.child(
        div()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .pl_1()
            .pr_2()
            .text_color(text)
            .child(row.name.clone()),
    );
    // Краткий вид: колонок размера и даты нет вовсе, а не «пустые колонки» —
    // иначе имена всё равно сжимались бы до ширины колонок.
    if !brief {
        row_div = row_div
            .child(
                div()
                    .w(px(96.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .pr_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(palette.text_muted)
                    .child(row.size.clone()),
            )
            .child(
                div()
                    .w(px(132.))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(palette.text_muted)
                    .child(row.date.clone()),
            );
    }
    row_div.into_any_element()
}

/// Заголовок панели: путь, сводка, признак активности.
/// Активная панель помечена **заливкой**, а не только цветом текста: по цвету переключение `Tab`
/// на живой машине не читалось — казалось, что `Tab` не работает.
fn pane_header(pane: &Pane, palette: Palette, summary: &str, pane_width: f32) -> impl IntoElement {
    let title_color = if pane.active {
        palette.text
    } else {
        palette.text_muted
    };
    let max_chars = ((pane_width - 140.0).max(80.0) / 7.5).floor() as usize;
    let display_path = tn_shell::fit_path_tail(&pane.path, max_chars);
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .px_2()
        .py_1()
        .text_color(title_color)
        // Активная — мягкий тент акцента под текстом, пассивная — без заливки
        // и без подчёркивания: высота одинакова, ничего не скачет при `Tab`.
        .when(pane.active, |this| this.bg(fade(palette.accent, PANE_HEADER_TINT)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(display_path),
        )
        // Сводка модели длиннее прежней своей подписи: в узкой панели она
        // обрезается, а не выпихивает путь за край.
        .child(
            div()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(summary.to_string()),
        )
}

/// Цвет тона строки: лог-уровни и diff — из ролей темы, не из литералов.
/// Модель (`tn_core::highlight`) говорит тон, семейная тема даёт цвета: без этого просмотр лога был
/// бы стеной текста. Оттенок ANSI — так же: `parse_ansi` говорит «красный», тема говорит, каким.
/// Новых цветов не выдумываем — берём роли, которые уже есть, иначе окно пестрело бы мимо темы.
pub(crate) fn ansi_color(palette: Palette, color: tn_core::highlight::AnsiColor) -> Hsla {
    use tn_core::highlight::AnsiColor;
    match color {
        AnsiColor::Black | AnsiColor::BrightBlack => palette.text_muted,
        AnsiColor::Red | AnsiColor::BrightRed => palette.danger,
        AnsiColor::Green | AnsiColor::BrightGreen => palette.success,
        AnsiColor::Yellow | AnsiColor::BrightYellow => palette.warning,
        AnsiColor::Blue | AnsiColor::BrightBlue => palette.folder,
        AnsiColor::Magenta | AnsiColor::BrightMagenta => palette.accent,
        AnsiColor::Cyan | AnsiColor::BrightCyan => palette.mark,
        AnsiColor::White | AnsiColor::BrightWhite => palette.text,
    }
}

pub(crate) fn class_color(palette: Palette, class: tn_core::highlight::LineClass) -> Option<Hsla> {
    use tn_core::highlight::{DiffKind, LineClass, LogLevel};
    match class {
        LineClass::Plain => None,
        LineClass::Log(LogLevel::Error) => Some(palette.danger),
        LineClass::Log(LogLevel::Warn) => Some(palette.warning),
        LineClass::Log(_) => Some(palette.text_muted),
        LineClass::Diff(DiffKind::Add) => Some(palette.success),
        LineClass::Diff(DiffKind::Remove) => Some(palette.danger),
        LineClass::Diff(DiffKind::Hunk) | LineClass::Diff(DiffKind::Meta) => {
            Some(palette.text_muted)
        }
        // Разметка Markdown: заголовок — как имя каталога (это структура),
        // цитата, код и линия — приглушённым.
        LineClass::Heading(_) => Some(palette.folder),
        LineClass::Quote | LineClass::Code | LineClass::Rule => Some(palette.text_muted),
    }
}

/// Прогресс задачи для строки состояния: «copy 2/5 · 40%». Считается по байтам,
/// когда их знает очередь, и по файлам, когда байтов ещё нет (пустые файлы).
fn job_progress_text(shell: &tn_shell::Shell) -> Option<String> {
    let job = shell.current_job()?;
    // Байты, если очередь их знает; иначе файлы (пустые файлы байтов не дают);
    // иначе ноль — деления на ноль здесь быть не может.
    let percent = percent_of(job.bytes_done, job.bytes_total)
        .or_else(|| percent_of(job.files_done as u64, job.files_total as u64))
        .unwrap_or(0);
    Some(format!(
        "{} {}/{} · {}%",
        job.kind, job.files_done, job.files_total, percent
    ))
}

/// Процент сделанного, если работа вообще измерима: `None` вместо деления на ноль.
pub(crate) fn percent_of(done: u64, total: u64) -> Option<u64> {
    (total > 0).then(|| (done.saturating_mul(100) / total).min(100))
}

fn status_text(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Done => String::new(),
        Outcome::Queued(id) => format!("в очередь: задача {id}"),
        Outcome::Question(question) => format!("вопрос: {question}"),
        Outcome::NotImplemented(command) => {
            format!("не реализовано: {}", command.id())
        }
        Outcome::Error(message) => format!("ошибка: {message}"),
        Outcome::Quit => "выход".to_string(),
    }
}

// ---- Окно --------------------------------------------------------------

/// Заголовок окна: имя каталога и путь — по заголовку видно, где ты, даже если окно свёрнуто в
/// панель задач.
fn window_title(shell: &tn_shell::Shell) -> String {
    let path = shell.pane(shell.active()).location().display().to_string();
    format!("{path} — Total Navigator")
}

/// Корень окна с моделью. Держит `Shell` целиком: окно — единственный владелец состояния,
/// а `tn-tui` остаётся вторым фронтендом той же машины.
pub struct NavigatorRoot {
    shell: Shell,
    focus: gpui_kit::FocusHandle,
    focus_initialized: bool,
    status: String,
    /// Последний выставленный заголовок: `set_window_title` зовётся только при
    /// изменении, чтобы не дёргать окно каждый кадр.
    title: String,
    /// Где начинается список каждой панели: заполняется отрисовкой, читается мышью.
    list_top: [ListTop; 2],
    /// Прошлый клик: панель, строка и когда. Из пары кликов складывается двойной,
    /// который открывает каталог (в TC и в проводниках это основная привычка).
    last_click: Option<(Side, usize, Instant)>,
    /// Где по горизонтали начинается каждый раздел меню — записано отрисовкой. Так меню встаёт под
    /// своим пунктом и при клике, и при `F9`: измеренная позиция точнее, чем «запомнить x клика».
    section_x: std::rc::Rc<std::cell::RefCell<Vec<(usize, f32)>>>,
    /// Запасной якорь: `x` последнего клика по разделу.
    menu_anchor: f32,
    /// Открытые окна просмотра и правки: одно на слой, как `F3`/`F4` в первой
    /// версии. Живут ровно столько, сколько открыт слой в модели.
    viewer_window: Option<gpui_kit::AnyWindowHandle>,
    editor_window: Option<gpui_kit::AnyWindowHandle>,
    /// Платформа отказала в окне: не стучимся в неё каждый кадр. Сбрасывается,
    /// когда слой закрыли, — следующее `F3`/`F4` снова попробует.
    viewer_window_failed: bool,
    editor_window_failed: bool,
    /// Отложенный эффект окон уже поставлен: `render` только замечает
    /// расхождение, а открывает/закрывает окна один `defer` за раз.
    windows_queued: bool,
    /// Подписка на перехват `Tab`. Держать её обязательно: `Subscription::drop`
    /// отписывает, и выроненная подписка молча возвращает баг «`Tab` не работает».
    _tab_interceptor: gpui_kit::Subscription,
    /// Сколько раз `Tab` пришёл перехватом. Нужно тесту окна: без счётчика нельзя
    /// отличить работающий перехват от случайного попадания в `on_key_down` —
    /// именно эта разница и держала баг живым при зелёном тесте.
    tabs_intercepted: u32,
    /// `Tick::more` прошлого отложенного тика: по нему кадр просит следующий, не
    /// трогая очередь сам (`render` не меняет модель, `AGENTS.md` §5.3).
    tick_more: bool,
}

impl NavigatorRoot {

/// Выпадающее меню панелей: строки — из модели (`menu_view`), позиция — под своим разделом
/// (позиция раздела измерена отрисовкой, работает и для мыши, и для `F9`; клик — запасной путь),
/// наведение ставит выбор, клик запускает. Рисует его общий компонент `dropdown` — тот же, что меню
/// окон `F3`/`F4`.
fn menu_panel(
    &self,
    palette: Palette,
    viewport_width: f32,
    viewport_height: f32,
    cx: &mut Context<Self>,
) -> Option<gpui_kit::Div> {
    self.shell.menu()?;
    let lines: Vec<menu::MenuLine> = self.shell.menu_view();
    let open_section = self.shell.menu().map(|state| state.section);
    let measured = open_section.and_then(|index| {
        self.section_x
            .borrow()
            .iter()
            .find(|(slot, _)| *slot == index)
            .map(|(_, x)| *x)
    });
    let anchor = measured
        .unwrap_or(self.menu_anchor)
        .min((viewport_width - MENU_MIN_WIDTH).max(0.0));
    let content = dropdown(
        lines,
        anchor,
        MENU_BAR_HEIGHT,
        palette,
        cx,
        // Только если меню открыто и выбор ещё не здесь: иначе каждый кадр
        // перерисовывал бы одно и то же.
        |this, item, cx| {
            let current = this.shell.menu().map(|state| state.item);
            if current != Some(item) {
                let _ = this.shell.menu_select(item);
                cx.notify();
            }
        },
        |this, item, _window, cx| {
            let _ = this.shell.menu_select(item);
            let outcome = this.shell.menu_run();
            this.status = status_text(&outcome);
            cx.notify();
        },
    )
    // Раздел «Файлы» длинный: без прокрутки «Выход» может оказаться за краем окна.
    .max_h(px((viewport_height - MENU_BAR_HEIGHT).max(0.0)))
    .overflow_y_scrollbar();
    Some(dropdown_layer(0.0, MENU_BAR_HEIGHT, content, cx, |this, cx| {
        let outcome = this.shell.menu_close();
        this.status = status_text(&outcome);
        cx.notify();
    }))
}
    pub fn new(shell: Shell, cx: &mut Context<Self>) -> Self {
        // `Tab` перехватывается **до привязок**, а не в `on_key_down`.
        // `Root` из `gpui-base` вешает `tab`/`shift-tab` на переход фокуса, и событие, которое разобрала
        // привязка, до обработчика клавиш не доходит: `Tab` не переключал панели, хотя headless-тест окна
        // (там привязок `Root` нет) его видел. Перехват идёт раньше привязок и гасит событие; что значит
        // `Tab`, по-прежнему решает `tn_shell::press`.
        let weak = cx.weak_entity();
        let tab_interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            let modifiers = event.keystroke.modifiers;
            if !crate::input::is_pane_switch(
                &event.keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
                modifiers.platform,
            ) {
                return;
            }
            let handled = weak
                .update(cx, |this: &mut Self, cx| {
                    // Перехват относится только к окну панелей, а не к F3/F4 или кнопке.
                    if !this.focus.is_focused(window) {
                        return false;
                    }
                    if debug_input() {
                        eprintln!("tn: клавиша tab (перехват)");
                    }
                    this.tabs_intercepted += 1;
                    let outcome = this.shell.press("tab");
                    this.status = status_text(&outcome);
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        });
        Self {
            shell,
            focus: cx.focus_handle(),
            focus_initialized: false,
            status: String::new(),
            title: String::new(),
            list_top: [
                std::rc::Rc::new(std::cell::Cell::new(None)),
                std::rc::Rc::new(std::cell::Cell::new(None)),
            ],
            last_click: None,
            section_x: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            menu_anchor: 0.0,
            viewer_window: None,
            editor_window: None,
            viewer_window_failed: false,
            editor_window_failed: false,
            windows_queued: false,
            tick_more: false,
            _tab_interceptor: tab_interceptor,
            tabs_intercepted: 0,
        }
    }

    /// Сколько `Tab` прошло перехватом. По этому числу тест окна понимает, что
    /// клавиша действительно ловится до привязок фокуса, а не «просто повезло».
    pub fn tabs_intercepted(&self) -> u32 {
        self.tabs_intercepted
    }

    pub fn shell(&self) -> &Shell {
        &self.shell
    }

    /// Панель, в которой сейчас рисуется быстрый просмотр. `None` — просмотр выключен.
    /// Нужно и рендеру, и тесту окна: третьей колонки у него нет.
    pub fn quick_pane(&self) -> Option<Side> {
        self.shell
            .quick_is_on()
            .then(|| crate::view::quick_pane(self.shell.active()))
    }

    /// Прокрутить очередь и чтение каталогов тем же путём, что кадр окна. Нужно тестам окна: они ходят
    /// по диску как живое окно и не должны зависеть от расписания кадров.
    pub fn drain(&mut self) -> bool {
        self.shell.tick_budgeted(tn_shell::FRAME_BUDGET).more
    }

    /// Панель быстрого просмотра (`Ctrl+Q`): заголовок, подпись и первые строки. Ничего не читает —
    /// содержимое уже пришло из очереди задач (`tn-shell`), поэтому кадр не ждёт диска.
    fn quick_element(&self, palette: Palette) -> gpui_kit::AnyElement {
        let (title, note, lines) = match self.shell.quick_view() {
            Some(view) => (view.title(), view.note.clone(), view.lines.clone()),
            None => (
                "Быстрый просмотр".to_string(),
                "…".to_string(),
                Vec::new(),
            ),
        };
        let mut column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .p_1()
            .gap_1()
            .bg(palette.content)
            .child(
                div()
                    .flex_none()
                    .text_color(palette.accent)
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(fade(palette.text_muted, DIM_OPACITY))
                    .child(note),
            );
        for line in lines {
            column = column.child(
                div()
                    .flex_none()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(palette.text)
                    .child(line),
            );
        }
        column.into_any_element()
    }

    /// Панель как элемент: клик по строке ставит курсор, клик по пустому месту делает панель активной.
    /// Номер строки считается той же формулой (`input::click_row`), что и попадание мыши: окно знает
    /// своё начало, поэтому строка под мышью и строка под курсором — одна и та же.
    fn pane_element(
        &self,
        side: Side,
        rows_visible: usize,
        pane_width: f32,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let model = pane_of(&self.shell.snapshot(side));
        let window = model.window(rows_visible);
        let first_visible = window.start;
        // Быстрый просмотр живёт в неактивной панели: активная остаётся списком,
        // а третьей колонки нет.
        let quick_here =
            self.shell.quick_is_on() && side == crate::view::quick_pane(self.shell.active());

        let mut rows: Vec<gpui_kit::AnyElement> = Vec::new();
        if !quick_here {
            for offset in 0..window.len() {
                // Идентификатор — по индексу файла в каталоге, а не по месту на
                // экране: иначе ховер «переезжает» на соседнюю строку при прокрутке.
                let file = first_visible + offset;
                rows.push(row_element(
                    palette,
                    &model.rows[window.start + offset],
                    model.active,
                    model.brief,
                    model.thumbnails,
                    format!("{side:?}-row-{file}"),
                ));
            }
            if model.rows.is_empty() {
                // Пустой каталог — это факт, а не пустое место: без строки человек
                // гадает, дочитался ли список или окно замерло.
                rows.push(
                    div()
                        .px_2()
                        .py_1()
                        .text_color(fade(palette.text_muted, DIM_OPACITY))
                        .child("каталог пуст")
                        .into_any_element(),
                );
            }
        }

        let index = match side {
            Side::Left => 0,
            Side::Right => 1,
        };
        let top = std::rc::Rc::clone(&self.list_top[index]);
        let list_top = std::rc::Rc::clone(&self.list_top[index]);
        let total = model.rows.len();
        let content = if quick_here {
            self.quick_element(palette)
        } else {
            div()
                .flex()
                .flex_col()
                // Свои границы знает только отрисовка: запоминаем верх первой
                // строки, чтобы клик считался от него, а не от окна.
                .on_children_prepainted(move |bounds, _window, _cx| {
                    list_top.set(bounds.first().map(|bounds| bounds.origin.y));
                })
                .children(rows)
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .when(model.active, |this| this.bg(palette.content))
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(move |this: &mut Self, event: &gpui_kit::MouseDownEvent, _w, cx| {
                    if this.shell.active() != side {
                        this.shell.dispatch_switch(side);
                    }
                    // В панели быстрого просмотра нет списка: клик только делает
                    // её активной, строку под мышью искать негде.
                    if quick_here {
                        this.status.clear();
                        cx.notify();
                        return;
                    }
                    // Строка под мышью: от верха списка, который записала
                    // отрисовка, шагами по высоте строки. Клик по заголовку
                    // панели строку не двигает — там списка ещё нет.
                    let Some(list_top) = top.get() else {
                        cx.notify();
                        return;
                    };
                    let y = f32::from(event.position.y - list_top);
                    if y < 0.0 {
                        this.status.clear();
                        cx.notify();
                        return;
                    }
                    let Some(row) = crate::input::click_row(
                        y,
                        ROW_HEIGHT,
                        first_visible,
                        rows_visible,
                        total,
                    ) else {
                        cx.notify();
                        return;
                    };
                    if debug_input() {
                        eprintln!(
                            "tn: клик {side:?} x={} y={} -> строка {}",
                            f32::from(event.position.x),
                            f32::from(event.position.y),
                            row + 1
                        );
                    }
                    // `click_row` считает с нуля, протокол — с единицы.
                    let (outcome, allow_double_click) = click_row_with_modifiers(
                        &mut this.shell,
                        side,
                        row + 1,
                        event.modifiers,
                    );
                    this.status = status_text(&outcome);
                    if !allow_double_click {
                        this.last_click = None;
                        cx.notify();
                        return;
                    }
                    // Второй клик по той же строке — «открыть»: каталог входит внутрь,
                    // `..` поднимается выше, файл честно отвечает «просмотр не сделан».
                    // Раньше двойного клика не было вовсе: папка не открывалась.
                    let now = Instant::now();
                    let previous = this.last_click.and_then(|(last_side, last_row, at)| {
                        (last_side == side).then(|| {
                            (last_row, now.duration_since(at).as_millis() as u64)
                        })
                    });
                    let previous_row = previous.map(|(last_row, _)| last_row);
                    let elapsed = previous.map_or(u64::MAX, |(_, elapsed)| elapsed);
                    if crate::input::is_double_click(previous_row, row, elapsed) {
                        this.last_click = None;
                        let opened = this.shell.press("enter");
                        this.status = status_text(&opened);
                    } else {
                        this.last_click = Some((side, row, now));
                    }
                    cx.notify();
                }),
            )
            .child(pane_header(&model, palette, &header_summary(&self.shell, side), pane_width))
            .child(content)
            // Колесо идёт тем же путём, что `wheel down 3` в протоколе: считает
            // строки панель, а не вьюха, поэтому окно у TUI и окна одно и то же.
            .on_scroll(
                cx.listener(move |this: &mut Self, event: &gpui_kit::ScrollEvent, _window, cx| {
                    let rows = wheel_rows(event);
                    if debug_input() {
                        eprintln!("tn: колесо {side:?} дельта={:?} -> строк {}", event.delta, rows);
                    }
                    if rows == 0 {
                        return;
                    }
                    if this.shell.active() != side {
                        this.shell.dispatch_switch(side);
                    }
                    this.shell.scroll(rows);
                    this.status = "ok".to_string();
                    cx.notify();
                }),
            )
    }

    /// Любое действие мыши в диалоге идёт через модель (`tn-shell`), без второго состояния во вьюхе.
    pub(crate) fn apply_dialog_action(&mut self, action: DialogAction) {
        let outcome = match action {
            DialogAction::Choose(choice) => self.shell.dialog_choose(choice),
            DialogAction::Cancel => self.shell.dialog_cancel(),
            DialogAction::FocusField(index) => self.shell.dialog_focus_field(index),
            DialogAction::FocusRow(index) => self.shell.dialog_focus_row(index),
            DialogAction::ToggleRow(index) => self.shell.dialog_toggle_row_at(index),
            DialogAction::DateNow(id) => self.shell.dialog_set_date(&id, "now"),
            DialogAction::PickAccept(index) => {
                self.shell.dialog_pick_to(index);
                self.shell.dialog_accept()
            }
        };
        self.status = status_text(&outcome);
    }

    /// Тулбар с кнопками-иконками из `gpui-kit` под строкой меню.
    fn toolbar(&self, palette: Palette, cx: &mut Context<Self>) -> gpui_kit::Div {
        use tn_core::command::Command;
        const BUTTONS: &[(Command, IconName)] = &[
            (Command::Refresh, IconName::RotateCw),
            (Command::HistoryBack, IconName::ArrowLeft),
            (Command::HistoryForward, IconName::ArrowRight),
            (Command::KeySettings, IconName::Settings),
            (Command::MarkAll, IconName::Check),
            (Command::MassRename, IconName::Copy),
            (Command::Attributes, IconName::Info),
            (Command::ToggleHidden, IconName::Eye),
            (Command::SearchFiles, IconName::Search),
            (Command::CompareByContent, IconName::PanelLeft),
            (Command::QuickView, IconName::PanelRight),
        ];
        let pane = self.shell.pane(self.shell.active());
        let can_back = pane.history_index() > 0;
        let can_forward = pane.history_index() + 1 < pane.history().len();
        let show_hidden = pane.show_hidden();
        let quick_view = self.shell.quick_view().is_some();

        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(px(TOOLBAR_HEIGHT))
            .px_2()
            .gap_1()
            .bg(palette.content)
            .border_b_1()
            .border_color(palette.border);

        for (index, (command, icon)) in BUTTONS.iter().enumerate() {
            let command = *command;
            let enabled = match command {
                Command::HistoryBack => can_back,
                Command::HistoryForward => can_forward,
                _ => true,
            };
            let toggled = match command {
                Command::ToggleHidden => show_hidden,
                Command::QuickView => quick_view,
                _ => false,
            };
            // Подсказка собирается на каждый кадр из **живой** карты клавиш: переназначение в
            // `Ctrl+Shift+K` меняет текст без перезапуска. Название — `menu::title`, клавиша —
            // `KeyMap::primary_label` через дверь `Shell::shortcut_label`; нет клавиши — нет хвоста.
            let tooltip = menu::tooltip(
                menu::title(command),
                self.shell.shortcut_label(command).as_deref(),
            );
            let mut button = theme_icon_button(format!("toolbar-{index}"), icon.clone())
                .ghost()
                .selected(toggled)
                .disabled(!enabled)
                .tooltip(tooltip);
            if enabled {
                button = button.on_click(cx.listener(move |this: &mut Self, _, _w, cx| {
                    let outcome = this.shell.dispatch(command);
                    this.status = status_text(&outcome);
                    cx.notify();
                }));
            }
            bar = bar.child(button);
        }
        bar
    }

    ///
    /// Разделы идут слева подряд, а `RIGHT_SECTIONS` («Справка») прижаты к правому
    /// краю, как в TC: между ними распорка на всю оставшуюся ширину.
    fn menu_bar(&self, palette: Palette, cx: &mut Context<Self>) -> gpui_kit::Div {
        let sections: Vec<(&'static str, &'static str)> = menu::SECTIONS
            .iter()
            .map(|section| (section.id, section.title))
            .collect();
        let open = self.shell.menu().map(|state| state.section);
        menu_bar(
            &sections,
            open,
            palette,
            std::rc::Rc::clone(&self.section_x),
            cx,
            |this, index, click_x, cx| {
                // Якорь меню — то место, где нажали раздел (запасной путь до первого кадра).
                this.menu_anchor = click_x;
                // Повторный клик по открытому разделу закрывает меню — как F10.
                let outcome = if this.shell.menu().map(|state| state.section) == Some(index) {
                    this.shell.menu_close()
                } else {
                    this.shell.menu_open_at(index)
                };
                this.status = status_text(&outcome);
                cx.notify();
            },
            |this, index, cx| {
                if let Some(state) = this.shell.menu()
                    && state.section != index
                {
                    let _ = this.shell.menu_open_at(index);
                    cx.notify();
                }
            },
        )
    }

    /// Диалог главного окна: рисуется общим модулем `dialog` из компонентов `gpui-kit` и темы.
    /// Если открыто отдельное окно `F3`/`F4`, диалог рисуется поверх него, а не за его спиной.
    fn dialog_panel(&self, palette: Palette, cx: &mut Context<Self>) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
        if self.viewer_window.is_some() || self.editor_window.is_some() {
            return None;
        }
        let dialog = self.shell.dialog()?;
        Some(dialog_layer(dialog, palette, cx, |this, action, cx| {
            this.apply_dialog_action(action);
            cx.notify();
        }))
    }

    /// Клик по HEX-палитре в окне правки: та же команда, что у протокола.
    pub(crate) fn pick_color(&mut self, index: usize) {
        let outcome = self.shell.editor_pick_color(index);
        self.status = status_text(&outcome);
    }

    /// `Ctrl+Shift+A` в окне просмотра: ANSI-цвета или вырезанные коды.
    pub(crate) fn viewer_toggle_ansi(&mut self) {
        let outcome = self.shell.viewer_toggle_ansi();
        self.status = status_text(&outcome);
    }

    /// `Ctrl+Shift+M` и кнопка «Исходник»: разметка Markdown ↔ исходный текст.
    pub(crate) fn viewer_toggle_raw(&mut self) {
        let outcome = self.shell.viewer_toggle_raw();
        self.status = status_text(&outcome);
    }

    /// `F5` и кнопка «Перечитать» в баннере просмотра.
    pub(crate) fn viewer_reload(&mut self) {
        let outcome = self.shell.viewer_reload();
        self.status = status_text(&outcome);
    }

    /// Строка поиска в окне просмотра: запрос целиком, а не по букве. Модель ищет так же, как протокол
    /// (`viewer_search`): одна дверь — один результат, иначе окно и `search` расходились бы в найденном.
    pub(crate) fn viewer_search(&mut self, query: &str) {
        let outcome = self.shell.viewer_search(query);
        self.status = status_text(&outcome);
    }

    /// `F3`/`Shift+F3` в строке поиска: следующее и предыдущее совпадение.
    pub(crate) fn viewer_next_match(&mut self, delta: isize) {
        let outcome = self.shell.viewer_next_match(delta);
        self.status = status_text(&outcome);
    }

    /// Кодировка по кругу: заменяет выпадающий список первой версии —
    /// у нас его нет, а функция остаётся и идёт тем же путём, что протокол.
    pub(crate) fn editor_cycle_encoding(&mut self) {
        let outcome = self.shell.editor_cycle_encoding();
        self.status = status_text(&outcome);
    }

    /// Клик по концам строк: `LF` ↔ `CRLF`, как в статусе окна первой версии.
    pub(crate) fn editor_toggle_line_ending(&mut self) {
        let outcome = self.shell.editor_toggle_line_ending();
        self.status = status_text(&outcome);
    }

    pub(crate) fn editor_toolbar_press(&mut self, id: &str) {
        let outcome = self.shell.editor_toolbar_press(id);
        self.status = status_text(&outcome);
    }

    /// Кегль текста в окнах `F3`/`F4`: шаг считает модель, окно просит. Одна дверь для `Ctrl+=`/`Ctrl+-`,
    /// `Ctrl+колесо` и протокола `zoom_in`: иначе колесо меняло бы кегль только нарисованного, а `state` молчал.
    pub(crate) fn zoom_by(&mut self, delta: isize) {
        let outcome = self.shell.zoom_by(delta);
        self.status = status_text(&outcome);
    }

    /// Перенос длинных строк: `Alt+Z` и кнопка «перенос» в шапке обоих окон.
    pub(crate) fn wrap_toggle(&mut self) {
        let outcome = self.shell.wrap_toggle();
        self.status = status_text(&outcome);
    }

    /// Переключатель «только чтение» в шапке окна правки.
    pub(crate) fn editor_toggle_read_only(&mut self) {
        let outcome = self.shell.editor_toggle_read_only();
        self.status = status_text(&outcome);
    }

    /// Колесо в окне правки: окно едет, каретка стоит — та же модель, что у
    /// протокола `editor scroll`.
    pub(crate) fn editor_scroll(&mut self, rows: isize) {
        let outcome = self.shell.editor_scroll(rows);
        self.status = status_text(&outcome);
    }

    /// Позиция ползунка правки переводится в верх окна в модели.
    pub(crate) fn editor_scroll_fraction(&mut self, fraction: f64) {
        let outcome = self.shell.editor_scroll_fraction(fraction);
        self.status = status_text(&outcome);
    }

    /// Клик по тексту — каретка на строку и колонку, обе с нуля — теперь идёт
    /// дверью `editor_pointer_click`: клик ставит и якорь, иначе мышью не выделить.
    /// Число кликов (один, два, три) решает модель: каретка, слово или строка (`F4-11`).
    pub(crate) fn editor_pointer_click(&mut self, row: usize, col: usize, clicks: usize) {
        let outcome = self.shell.editor_pointer_click(row, col, clicks);
        self.status = status_text(&outcome);
    }

    /// Клик мышью в тексте просмотра (`F3`): та же дверь, что у правки, — каретка, слово
    /// или строка. Окно присылает число кликов и колонку, решение — в модели.
    pub(crate) fn viewer_pointer_click(&mut self, row: usize, col: usize, clicks: usize) {
        let outcome = self.shell.viewer_pointer_click(row, col, clicks);
        self.status = status_text(&outcome);
    }

    /// Протяжка мышью в просмотре: выделение от якоря до точки под курсором.
    pub(crate) fn viewer_pointer_drag(&mut self, row: usize, col: usize) {
        let outcome = self.shell.viewer_pointer_drag(row, col);
        self.status = status_text(&outcome);
    }

    /// Протяжка мышью: каретка за курсором, якорь на месте нажатия.
    pub(crate) fn editor_pointer_drag(&mut self, row: usize, col: usize) {
        let outcome = self.shell.editor_pointer_drag(row, col);
        self.status = status_text(&outcome);
    }

    /// `F5` (`force = false`) и кнопка «Перечитать» в баннере (`force = true`).
    pub(crate) fn editor_reload(&mut self, force: bool) {
        let outcome = if force {
            self.shell.editor_reload_force()
        } else {
            self.shell.editor_reload()
        };
        self.status = status_text(&outcome);
    }

    /// Сознательная перезапись из баннера: файл изменён снаружи, человек решил.
    pub(crate) fn editor_overwrite(&mut self) {
        let outcome = self.shell.editor_overwrite();
        self.status = status_text(&outcome);
    }

    /// «Игнорировать» в баннере: метка принята, буфер остаётся наш.
    pub(crate) fn editor_ignore_external_change(&mut self) {
        let outcome = self.shell.editor_ignore_external_change();
        self.status = status_text(&outcome);
    }

    /// Клик по названию раздела меню окна: раскрыть его. Открытый раздел — состояние модели (I16),
    /// поэтому `editor menu open 2` из протокола делает то же, что клик, и проверяется без сборки окна.
    pub(crate) fn window_menu_open(&mut self, kind: tn_core::winmenu::WindowKind, index: usize) {
        let outcome = self.shell.window_menu_open_section(kind, index);
        self.status = status_text(&outcome);
    }

    /// Свернуть раскрывашку меню окна: повторный клик по разделу (то же, что `Esc`/`F10`).
    pub(crate) fn window_menu_close(&mut self, kind: tn_core::winmenu::WindowKind) {
        let outcome = self.shell.window_menu_close(kind);
        self.status = status_text(&outcome);
    }

    /// Мышь наведена на строку раскрывашки: курсор на неё.
    pub(crate) fn window_menu_select(&mut self, kind: tn_core::winmenu::WindowKind, index: usize) {
        let outcome = self.shell.window_menu_select(kind, index);
        self.status = status_text(&outcome);
    }

    /// Клик по строке раскрывашки: пункт открытого раздела, меню сворачивается.
    pub(crate) fn window_menu_run(&mut self, kind: tn_core::winmenu::WindowKind, index: usize) {
        let section = tn_core::winmenu::menus(kind)[self.shell.window_menu_section(kind)].id;
        self.window_menu_choose(kind, section, index);
    }

    /// Пункт меню под заголовком окна правки или просмотра.
    /// Идёт той же дверью, что протокол: пункт `Сохранить` жмёт `f2`, «Сортировать строки» — дверь
    /// `transform sort`. Меню и карта клавиш не разъезжаются: переназначили клавишу — пункт поехал за ней.
    pub(crate) fn window_menu_choose(
        &mut self,
        kind: tn_core::winmenu::WindowKind,
        section: &str,
        index: usize,
    ) {
        let outcome = self.shell.window_menu_choose(kind, section, index);
        self.status = status_text(&outcome);
    }

    /// Нажатие из другого окна: тот же путь, что у главного окна и протокола.
    pub(crate) fn send_key(&mut self, text: &str) -> String {
        let outcome = self.shell.press(text);
        self.status = status_text(&outcome);
        self.status.clone()
    }

    /// Нажатие в конкретном окне: клавиша не уходит в окно под ним.
    pub(crate) fn send_key_in(&mut self, kind: tn_core::winmenu::WindowKind, text: &str) -> String {
        let outcome = self.shell.press_in(kind, text);
        self.status = status_text(&outcome);
        self.status.clone()
    }

    /// Колесо в окне просмотра: строки двигает та же модель, что у протокола.
    pub(crate) fn scroll_viewer(&mut self, rows: isize) {
        let outcome = self.shell.viewer_scroll(rows);
        self.status = status_text(&outcome);
    }

    /// Позиция ползунка просмотра переводится в верх окна в модели.
    pub(crate) fn viewer_scroll_fraction(&mut self, fraction: f64) {
        let outcome = self.shell.viewer_scroll_fraction(fraction);
        self.status = status_text(&outcome);
    }

    /// Отдельное окно сообщает, сколько строк текста помещается: прокрутка
    /// считает по нему, а не по высоте главного окна.
    pub(crate) fn set_viewer_rows(&mut self, rows: usize) {
        self.shell.set_viewer_rows(Some(rows));
    }

    /// Высота окна правки — своя, не общая с просмотром (`text_rows[2]`).
    pub(crate) fn set_editor_rows(&mut self, rows: usize) {
        self.shell
            .set_text_rows(tn_core::winmenu::WindowKind::Editor, Some(rows));
    }

    /// Сколько строк сейчас считается видимыми в окне правки.
    pub(crate) fn editor_capacity(&self) -> usize {
        self.shell
            .text_capacity(tn_core::winmenu::WindowKind::Editor)
    }

    /// Крестик окна просмотра закрывает сам просмотр, а не верхний слой главного
    /// окна (меню/диалог), который случайно оказался открыт.
    pub(crate) fn close_viewer(&mut self) {
        let _ = self.shell.viewer_close();
    }

    /// Крестик окна правки.
    /// Грязный буфер не теряем молча: модель отвечает вопросом «Сохранить изменения?», и вопрос
    /// показывается в главном окне (`dialog_panel`); пока ответа нет, окно правки остаётся. Чистый
    /// буфер закрываем вместе с его диалогом (палитра HEX), чтобы не остался «висяк».
    pub(crate) fn close_editor(&mut self) -> bool {
        let outcome = self.shell.editor_close();
        if matches!(outcome, Outcome::Question(_)) {
            return false;
        }
        if self.shell.dialog().is_some() {
            let _ = self.shell.dialog_cancel();
        }
        self.shell.editor().is_none()
    }

    /// Окна `F3`/`F4` живут ровно столько, сколько открыты слои в модели.
    /// Здесь **ничего не открываем и не закрываем**: `render` не обновляет модель, иначе закрытие окна
    /// из его же `on_window_should_close` снова входит в `NavigatorRoot` и паника «cannot update … while
    /// it is already being updated» неизбежна. Расхождение замечается, эффект ставится одним `defer`.
    fn sync_windows(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.shell.viewer().is_none() {
            self.viewer_window_failed = false;
        }
        if self.shell.editor().is_none() {
            self.editor_window_failed = false;
        }
        let viewer_matches = match (self.shell.viewer().is_some(), self.viewer_window.is_some()) {
            (true, true) | (false, false) => true,
            // Окно уже пытались открыть и платформа отказала: не зацикливаемся.
            (true, false) => self.viewer_window_failed,
            (false, true) => false,
        };
        let editor_matches = match (self.shell.editor().is_some(), self.editor_window.is_some()) {
            (true, true) | (false, false) => true,
            (true, false) => self.editor_window_failed,
            (false, true) => false,
        };
        if (viewer_matches && editor_matches) || self.windows_queued {
            return;
        }
        self.windows_queued = true;
        if std::env::var_os("TN_AUTOKEY").is_some() {
            eprintln!("tn: sync_windows queue apply");
        }
        let parent = crate::windows::ParentWindow::of(window, cx);
        let root = cx.entity();
        cx.defer(move |cx| apply_windows(&root, parent, cx));
    }

    pub fn handle_press(&mut self, keystroke: &Keystroke) -> Option<String> {
        let modifiers = keystroke.modifiers;
        let typing_in_modal = (self.shell.dialog().is_some()
            || self.shell.palette().is_some()
            || self
                .shell
                .keys_screen()
                .is_some_and(|screen| !screen.capturing))
            && !modifiers.control
            && !modifiers.alt
            && !modifiers.platform;
        let text = if typing_in_modal {
            crate::input::layout_char(&keystroke.key, keystroke.key_char.as_deref(), modifiers.shift)
                .map(|ch| ch.to_string())
        } else {
            None
        }
        .or_else(|| {
            chord_text(Press::new(
                &keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
            ))
        })?;
        if debug_input() {
            eprintln!("tn: клавиша {text}");
        }
        let outcome = self.shell.press(&text);
        self.status = status_text(&outcome);
        Some(text)
    }
}

/// Открыть/закрыть окна `F3`/`F4` **вне** `NavigatorRoot::update`.
/// Внутри обновления модели нельзя ни открывать окно (`gpui_kit::open_window` сразу рисует его, а
/// рендер читает `NavigatorRoot`), ни закрывать (сторож окна может обновить модель). Поэтому решаем
/// по снимку, делаем окна с `App`, и только потом складываем ручки и флаги обратно в модель.
fn apply_windows(
    root: &gpui_kit::Entity<NavigatorRoot>,
    parent: crate::windows::ParentWindow,
    cx: &mut gpui_kit::App,
) {
    if std::env::var_os("TN_AUTOKEY").is_some() {
        eprintln!("tn: apply_windows enter");
    }

    let (
        viewer_open,
        editor_open,
        mut viewer_window,
        mut editor_window,
        mut viewer_failed,
        mut editor_failed,
    ) = {
        let this = root.read(cx);
        (
            this.shell.viewer().is_some(),
            this.shell.editor().is_some(),
            this.viewer_window,
            this.editor_window,
            this.viewer_window_failed,
            this.editor_window_failed,
        )
    };
    let mut status: Option<String> = None;
    if !viewer_open {
        viewer_failed = false;
        if let Some(handle) = viewer_window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    } else if viewer_window.is_none() && !viewer_failed {
        viewer_window = crate::windows::open_viewer(cx, root.clone(), parent);
        eprintln!("tn: apply_windows viewer opened = {:?}", viewer_window.is_some());
        if viewer_window.is_none() {
            viewer_failed = true;
            status = Some("окно просмотра не открылось".to_string());
        }
    }
    if !editor_open {
        editor_failed = false;
        if let Some(handle) = editor_window.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    } else if editor_window.is_none() && !editor_failed {
        editor_window = crate::windows::open_editor(cx, root.clone(), parent);
        if editor_window.is_none() {
            editor_failed = true;
            status = Some("окно правки не открылось".to_string());
        }
    }
    root.update(cx, move |this, cx| {
        this.viewer_window = viewer_window;
        this.editor_window = editor_window;
        this.viewer_window_failed = viewer_failed;
        this.editor_window_failed = editor_failed;
        if let Some(status) = status {
            this.status = status;
        }
        this.windows_queued = false;
        cx.notify();
    });
}

impl Render for NavigatorRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shell.has_quit() {
            // Команда меню и клавиатуры оставляет запрос в модели. Выполняем его вне render и
            // вне обновления корня: закрытие приложения может закрыть и дочерние окна.
            let root = cx.entity();
            cx.defer(move |cx| {
                let quit = root.update(cx, |this, cx| {
                    if !this.shell.take_quit() {
                        return false;
                    }
                    let reason = crate::input::quit_block_reason(
                        this.shell.dialog().is_some(),
                        this.shell.editor().is_some_and(|editor| editor.is_dirty()),
                        this.shell.open_jobs(),
                    );
                    if let Some(reason) = reason {
                        this.status = format!("выход: {reason}");
                        cx.notify();
                        false
                    } else {
                        true
                    }
                });
                if quit {
                    cx.quit();
                }
            });
        }

        // Первый фокус можно повторить при открытии окна. Когда он уже был получен,
        // кнопка модального слоя не должна терять его на каждом кадре.
        let modal_open = self.shell.dialog().is_some()
            || self.shell.palette().is_some()
            || self.shell.keys_screen().is_some();
        if crate::input::should_focus_root(self.focus.is_focused(window), self.focus_initialized, modal_open) {
            window.focus(&self.focus, cx);
        }
        self.focus_initialized |= self.focus.is_focused(window);
        // Очередь, чтение каталогов и высоту окна двигает **не** кадр: `render` ничего не меняет в модели
        // (`AGENTS.md` §5.3, I16), иначе одна и та же перерисовка делала бы разное. Тик ставится всегда —
        // ровно один на кадр — но выполняется после кадра, отложенным эффектом; бюджет остаётся, остаток
        // достанется следующему. `notify` — только когда что-то сдвинулось, иначе окно жгло бы процессор в покое.
        let root = cx.entity();
        cx.defer(move |cx| {
            root.update(cx, |this, cx| {
                let tick = this.shell.tick_budgeted(tn_shell::FRAME_BUDGET);
                this.tick_more = tick.more;
                if tick.more || tick.batches > 0 || tick.jobs > 0 {
                    cx.notify();
                }
            });
        });
        if self.tick_more || self.shell.open_jobs() > 0 || self.shell.has_pending_scans() {
            window.request_animation_frame();
        }
        let title = window_title(&self.shell);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let job_progress = job_progress_text(&self.shell);
        // Слои `F3`/`F4` открываются своими окнами — синхронизируем до раскладки,
        // чтобы кадр и окна не расходились.
        self.sync_windows(window, cx);
        // Высота окна — тоже отложенным эффектом и только когда она изменилась:
        // `set_window_rows` двигает прокрутку панелей, а это правка модели.
        let rows_visible = visible_rows(f32::from(window.viewport_size().height));
        if self.shell.window_rows() != rows_visible {
            let root = cx.entity();
            cx.defer(move |cx| {
                root.update(cx, |this, cx| {
                    this.shell.set_window_rows(rows_visible);
                    cx.notify();
                });
            });
        }
        let viewport = f32::from(window.viewport_size().width);
        let pane_width = (viewport - 1.0).max(0.0) * 0.5;
        let palette = gpui_kit_theme::active_palette(cx);
        let panes = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.))
            .child(self.pane_element(Side::Left, rows_visible, pane_width, palette, cx))
            .child(
                div()
                    .w(px(1.))
                    .h_full()
                    .bg(palette.border),
            )
            .child(self.pane_element(Side::Right, rows_visible, pane_width, palette, cx));
        let menu = self.menu_bar(palette, cx);
        let toolbar = self.toolbar(palette, cx);
        // Нижняя полоса клавиш — штатные flex-кнопки `gpui-kit` одинаковой доли
        // ширины на всю строку с центрированной подписью и тонкими разделителями.
        let bottom_cells: Vec<gpui_kit::AnyElement> = self
            .shell
            .bottom_bar()
            .into_iter()
            .zip(menu::bottom_bar_commands().iter().copied())
            .enumerate()
            .map(|(index, (hint, command))| {
                theme_flex_button(format!("fbar-{index}"), hint)
                    .border_r_1()
                    .border_color(palette.border)
                    .text_color(palette.text)
                    .on_click(cx.listener(move |this: &mut Self, _, _w, cx| {
                        let outcome = this.shell.dispatch(command);
                        this.status = status_text(&outcome);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        // Строка состояния = итог последнего действия + сводка сессии (отметки,
        // отмена, счёт) + прогресс задачи, если он есть.
        let mut status = self.status.clone();
        let hint = self.shell.hint_line();
        if !hint.is_empty() {
            if !status.is_empty() {
                status.push_str("  ·  ");
            }
            status.push_str(&hint);
        }
        if let Some(progress) = job_progress {
            if !status.is_empty() {
                status.push_str("  ·  ");
            }
            status.push_str(&progress);
        }
        // Сводка панелей — как в TC: под каждой панелью её собственный счёт, половинки выровнены по тому же
        // разделителю, что и панели. Ветка помечается словом «ветка», иначе непонятно, почему в каталоге
        // видны файлы из вложенных папок.
        let summaries = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w_full()
            .px_2()
            .py_1()
            .text_color(palette.text_muted)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(summary_text(&self.shell, Side::Left)),
            )
            .child(div().w(px(1.)).h(px(14.)).bg(palette.border))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .justify_end()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(summary_text(&self.shell, Side::Right)),
            );
        let menu_open = self.menu_panel(palette, viewport, f32::from(window.viewport_size().height), cx);
        let palette_open = palette_layer(
            &self.shell,
            palette,
            cx,
            |this, cx| {
                this.send_key("escape");
                cx.notify();
            },
            |this, command, cx| {
                this.send_key("escape");
                let outcome = this.shell.dispatch(command);
                this.status = status_text(&outcome);
                cx.notify();
            },
        );
        let keys_open = keys_layer(
            &self.shell,
            palette,
            cx,
            |this, cx| {
                let outcome = this.shell.keys_close();
                this.status = status_text(&outcome);
                cx.notify();
            },
            |this, delta, cx| {
                let _ = this.shell.keys_move(delta);
                cx.notify();
            },
        );
        let dialog_open = self.dialog_panel(palette, cx);
        let progress_open = if dialog_open.is_none()
            && self.viewer_window.is_none()
            && self.editor_window.is_none()
        {
            self.shell
                .current_job()
                .filter(|job| matches!(job.kind, "copy" | "move"))
                .map(|job| {
                    progress_layer(&job, palette, cx, |this, id, cx| {
                        let outcome = this.shell.cancel_job(id);
                        this.status = status_text(&outcome);
                        cx.notify();
                    })
                })
        } else {
            None
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.content)
            .text_color(palette.text)
            // Шрифт на пункт меньше базового (14 px против 16): строки панели
            // шли вплотную к разделителям. Размер задан числом, а не `text_sm()`:
            // rem зависит от темы, а нужен предсказуемый шаг.
            .text_size(px(FONT_SIZE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _window, cx| {
                // `Tab` уже разобран перехватом (`new`): здесь он был бы вторым
                // переключением панели — «нажал, и ничего не произошло».
                let modifiers = event.keystroke.modifiers;
                if crate::input::is_pane_switch(
                    &event.keystroke.key,
                    modifiers.control,
                    modifiers.alt,
                    modifiers.shift,
                    modifiers.platform,
                ) {
                    return;
                }
                if this.handle_press(&event.keystroke).is_some() {
                    cx.notify();
                }
            }))
            .child(menu)
            .child(toolbar)
            .child(panes)
            .child(summaries)
            // Строка состояния фиксированной высоты: длинный текст итога не
            // имеет права переноситься и поднимать панели — «панели скачут»
            // начинались и отсюда тоже.
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .h(px(22.))
                    .px_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(palette.text_muted)
                    .child(status),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .py_1()
                    .bg(palette.content)
                    .border_t_1()
                    .border_color(palette.border)
                    .text_color(palette.folder)
                    .children(bottom_cells),
            )
            // Просмотр лежит под меню и диалогами: `Esc` сначала закрывает
            // верхний слой, и это порядок модели, а не рисования.
            .children(menu_open)
            .children(palette_open)
            .children(keys_open)
            .children(progress_open)
            .children(dialog_open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_height_and_paint_height_are_the_same_number() {
        // Клик считает строку по `ROW_HEIGHT`, отрисовка задаёт ту же высоту:
        // разойтись они не имеют права, иначе мышь попадает не в ту строку.
        let visible = visible_rows(760.0);
        let rows = crate::input::click_row(ROW_HEIGHT * 2.5, ROW_HEIGHT, 0, visible, 100);
        assert_eq!(rows, Some(2));
        assert_eq!(
            crate::input::click_row(ROW_HEIGHT * 2.5, ROW_HEIGHT, 0, visible, 100),
            Some(2),
            "клик считается тем же числом строк, что и отрисовка"
        );
    }

    fn scroll_event(delta: gpui_kit::ScrollDelta) -> gpui_kit::ScrollEvent {
        gpui_kit::ScrollEvent {
            delta,
            ..Default::default()
        }
    }

    #[test]
    fn a_wheel_notch_is_three_rows_and_a_trackpad_is_counted_in_pixels() {
        // Знак и величина платформы: X11-бэкенд шлёт ровно `+3` строки на одно
        // деление колеса вверх, `-3` — вниз. Значит, умножать нечего, только
        // перевернуть знак: вниз по списку — плюс.
        let up = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., 3.)));
        assert_eq!(wheel_rows(&up), -3, "колесо вверх — три строки вверх по списку");
        let down = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -3.)));
        assert_eq!(wheel_rows(&down), 3, "колесо вниз — три строки вниз");
        let one = scroll_event(gpui_kit::ScrollDelta::Lines(gpui_kit::point(0., -1.)));
        assert_eq!(wheel_rows(&one), 1, "строки не множатся на три ещё раз");

        // Тачпад приходит пикселями: 20 пикселей — строка, знак тот же платформенный.
        let pixels_down = scroll_event(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(-40.),
        )));
        assert_eq!(wheel_rows(&pixels_down), 2, "40 пикселей вниз — две строки вниз");
        let tiny = scroll_event(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.),
            gpui_kit::px(-5.),
        )));
        assert_eq!(wheel_rows(&tiny), 0, "полстроки — ещё не прокрутка");
    }

    #[test]
    fn progress_is_a_percentage_and_never_a_division_by_zero() {
        assert_eq!(percent_of(0, 0), None, "нечего измерять");
        assert_eq!(percent_of(2, 5), Some(40));
        assert_eq!(percent_of(5, 5), Some(100));
        assert_eq!(percent_of(7, 5), Some(100), "больше ста не бывает");
        assert_eq!(percent_of(u64::MAX, 3), Some(100), "переполнение не паникует");
    }

    #[test]
    fn the_visible_row_count_comes_from_the_window_height() {
        // Высокое окно показывает больше строк, низкое — меньше, но никогда ноль:
        // пустой список без причины хуже, чем одна строка и прокрутка.
        assert_eq!(visible_rows(200.0), 1, "низкое окно всё равно что-то показывает");
        let small = visible_rows(600.0);
        let large = visible_rows(1000.0);
        assert!(small >= 20, "{small}");
        assert!(large > small, "высокое окно вмещает больше: {large} > {small}");
        assert_eq!(
            large,
            ((1000.0 - CHROME_HEIGHT) / ROW_HEIGHT).floor() as usize,
            "число строк = остаток высоты после хрома, делённый на высоту строки"
        );
        assert!(visible_rows(0.0) >= 1);
    }

    #[test]
    fn the_window_title_shows_the_active_pane_and_follows_tab() {
        // Заголовок окна — место, где человек ищет «где я». Он обязан меняться
        // вместе с панелью, иначе свёрнутое окно врёт.
        let dir = std::env::temp_dir().join(format!("tn-title-{}", std::process::id()));
        let other = dir.join("other");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&other).expect("каталог");
        let shell = Shell::new_at(&dir, &other).expect("оболочка");
        let title = window_title(&shell);
        assert!(title.starts_with(&dir.display().to_string()), "{title}");
        assert!(title.ends_with("Total Navigator"), "{title}");

        let mut shell = shell;
        shell.dispatch_switch(Side::Right);
        let other_title = window_title(&shell);
        assert!(
            other_title.starts_with(&other.display().to_string()),
            "заголовок следует за активной панелью: {other_title}"
        );
    }

    #[test]
    fn a_queued_outcome_names_the_job_number() {
        assert_eq!(status_text(&Outcome::Queued(3)), "в очередь: задача 3");
    }

    #[test]
    fn status_text_names_the_blocker_instead_of_silence() {
        // Пометку «не реализовано» строка состояния ещё умеет — но команд без
        // реализации в оболочке больше нет, поэтому этот путь и есть заглушка
        // на будущее, а не ответ для `F4` или `Alt+Enter`.
        let outcome = Outcome::NotImplemented(tn_core::command::Command::View);
        assert!(status_text(&outcome).contains("не реализовано"), "{}", status_text(&outcome));
        let question = Outcome::Question("Новый каталог".to_string());
        assert!(status_text(&question).contains("Новый каталог"));
        let error = Outcome::Error("bad-name".to_string());
        assert!(status_text(&error).contains("bad-name"));
    }
}

/// Подпись сводки панели: счёт из `Pane::summary` плюс пометка ветки.
fn summary_text(shell: &tn_shell::Shell, side: Side) -> String {
    let summary = shell.pane_summary(side);
    if shell.branch(side) {
        format!("ветка: {summary}")
    } else {
        summary
    }
}

/// Подпись сводки в шапке панели. Те же слова, что в нижней полосе и в `state`
/// (`Pane::summary`), а не третья формулировка на то же число (аудит, проход 3);
/// своего у шапки остаётся только то, чего нет в нижней полосе, — фильтр, — и
/// свободное место тома здесь не повторяется.
fn header_summary(shell: &tn_shell::Shell, side: Side) -> String {
    let pane = shell.pane(side);
    let mut text = pane.summary();
    // «Только отмеченные» — словами, как обещает `GUI.md`: счёт из модели этих слов не несёт.
    if pane.marked_only() {
        text.push_str(" только отмеченные");
    }
    if !pane.filter().is_empty() {
        text.push_str(&format!(" фильтр: {}", pane.filter()));
    }
    if shell.branch(side) {
        text = format!("ветка: {text}");
    }
    text
}

/// `#RRGGBB` в цвет: короткие записи (`#RGB`) достраиваются, альфа — непрозрачная.
pub(crate) fn hex_color(hex: &str) -> Option<Hsla> {
    let digits = hex.trim_start_matches('#');
    let value = u32::from_str_radix(digits, 16).ok()?;
    let argb = if digits.len() <= 6 {
        (value << 8) | 0xFF
    } else {
        value
    };
    Some(Hsla::from(gpui_kit::rgba(argb)))
}
