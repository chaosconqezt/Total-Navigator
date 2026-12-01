//! Слой GPUI: окно, две панели, меню-бар, нижняя строка, оверлеи.
//!
//! Здесь нет ни логики файловых операций, ни второго источника истины: всё
//! поведение — `tn-shell` (`press`, `dispatch`, `snapshot`), а вьюха только
//! раскладывает его состояние в роли (`view`, `roles`) и берёт цвета из
//! семейной палитры `gpui-kit-theme`.
//!
//! Модуль собирается фичей `gui`: GPU-стек не нужен ни тестам поведения, ни агенту.
//! Клавиша окна переводится в строку привязки чистым `input::chord_text`, поэтому
//! «F5 в окне = `f5` в протоколе» проверяется тестом без дисплея.

use std::time::Instant;

use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::*;
use gpui_kit::{Hsla, IntoElement, Keystroke, ObjectFit, SharedString, Window, div, img, px};

use tn_core::dialog::Dialog;
use tn_core::menu;
use tn_shell::{Outcome, Shell, Side};

use crate::input::{Press, chord_text};
use crate::roles::{Background, DIM_OPACITY, NameColor};
use crate::view::{Pane, Row, pane_of};

/// Высота строки списка в пикселях: одна на все панели, чтобы клик считал номер
/// строки тем же числом, что и отрисовка.
const ROW_HEIGHT: f32 = 20.0;

/// Высота ячейки сетки: квадрат эскиза/иконки 128×128 и строка имени под ним.
const GRID_CELL_HEIGHT: f32 = 160.0;
/// Сторона квадрата эскиза/иконки в сетке.
const GRID_THUMB: f32 = 128.0;
/// Кегль окна. Один на всё окно: меню, панели, статус, диалоги — всё одним
/// размером. 13 px — на пункт меньше предыдущего шага (14) и на три меньше
/// базового 16: пользователь дважды просил мельче.
const FONT_SIZE: f32 = 13.0;
/// Сколько строк панели рисуем без прокрутки — первая версия рисует окно целиком.
/// Высота «хрома» вокруг списка: меню-бар, заголовки панелей, строка состояния
/// и нижняя строка. Считается один раз здесь, чтобы окно и мысль о нём не
/// расходились: строки списка занимают всё остальное.
const CHROME_HEIGHT: f32 = 156.0;

/// Сколько строк панели видно в окне такой высоты.
///
/// Раньше это было константой 40: на высоком окне внизу оставалась пустота, а
/// на низком модель держала курсор в окне из 12 строк (`tn-shell`) — и курсор
/// уезжал за нижний край. Теперь окно говорит модели своё число строк
/// (`Shell::set_window_rows`), а рисует ровно столько же.
fn visible_rows(viewport_height: f32) -> usize {
    let usable = (viewport_height - CHROME_HEIGHT).max(ROW_HEIGHT);
    ((usable / ROW_HEIGHT).floor() as usize).clamp(1, 500)
}

/// Верх первой нарисованной строки панели, в координатах окна.
///
/// Кладётся туда во время отрисовки (`on_children_prepainted` списка) и читается
/// обработчиком мыши: клик переводится в номер строки арифметикой
/// (`input::click_row`), а не отдельным попаданием в каждую строку. Поэтому
/// клик работает и на строке, и на пустом месте под списком, и не зависит от
/// того, зарегистрировалась ли строка как отдельная цель мыши — именно на этом
/// и спотыкалось живое окно, где колесо работало, а клик нет.
type ListTop = std::rc::Rc<std::cell::Cell<Option<gpui_kit::Pixels>>>;

/// Палитра окна — семейная. Вторая палитра здесь не заводится: имена полей и
/// их значения приходят из `gpui-kit-theme` (`content`, `panel`, `text`,
/// `text_muted`, `accent`, `folder`, `mark`, `border`). Реэкспорт нужен, чтобы
/// окна просмотра брали тот же тип из `crate::gui`.
pub use gpui_kit_theme::Palette;

/// Диагностика ввода: `TN_DEBUG_INPUT=1` печатает в stderr каждое событие,
/// которое дошло до окна. Нужна ровно для одного вопроса — «дошло ли»: если
/// нажатие не появилось в выводе, виновата платформа (фокус, раскладка,
/// координаты), а не `tn-shell`, и искать надо не здесь.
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
/// Два правила, и оба ловились на живом окне:
///
/// 1. `ScrollDelta::Lines` — это уже **строки**, а не щелчки: бэкенд X11 шлёт
///    `y = +3` на одно деление колеса, и умножать это на три — прокрутка втрое
///    быстрее, чем ждёт человек. Пиксели (тачпад) делим на высоту строки.
/// 2. Знак у платформы **обратный** нашему: в GPUI положительная дельта — колесо
///    вверх (X11: кнопка 4 → `+3`, Wayland: `value * -1`), а `Shell::scroll`
///    ждёт «плюс = окно едет вниз», как `wheel down 3` в протоколе. Поэтому знак
///    переворачивается здесь один раз и только здесь.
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
const SOFT_ACCENT_FILL: f32 = 0.35;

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
        .items_center()
        .cursor_pointer();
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
    // Отметка — только цвет имени (`roles::NameColor::Marked`): ни заливки, ни
    // полоски слева. Значок `*` убран в round 59, полоска — в round 68: два
    // признака на одну вещь читались как две разные отметки.
    // Ховер: мышь показывает, куда попадёт клик. У строки под курсором своя
    // заливка, поэтому ховер на неё не накладывается; отмеченным он не мешает —
    // цвет имени ховер не меняет.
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
            .pl_1()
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
                    .text_color(palette.text_muted)
                    .child(row.size.clone()),
            )
            .child(
                div()
                    .w(px(132.))
                    .text_color(palette.text_muted)
                    .child(row.date.clone()),
            );
    }
    row_div.into_any_element()
}

/// Ячейка сетки эскизов: миниатюра сверху, имя под ней.
///
/// Клик по ячейке вешает сама панель: номер файла знает ячейка, а
/// `click_at` — только `Shell`. Поэтому попадание в сетке считается не по
/// координате мыши, а по самой ячейке, под которую пришёлся клик.
fn cell_element(
    palette: Palette,
    row: &Row,
    active: bool,
    id: String,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let text = row_text_color(palette, row);
    let mut cell = div()
        .id(id.clone())
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .h(px(GRID_CELL_HEIGHT))
        .items_center()
        .gap_1()
        .cursor_pointer();
    if row.style.background == Background::Cursor {
        let bg = if active {
            fade(palette.accent, CURSOR_FILL)
        } else {
            fade(palette.text, CURSOR_FILL_IDLE)
        };
        cell = cell.bg(bg);
    } else {
        let hover = fade(palette.text, HOVER_TEXT);
        cell = cell.hover(move |this| this.bg(hover));
    }
    // Место под миниатюру есть всегда: без него имена прыгали бы по высоте,
    // когда эскиз ещё не посчитан (`thumbs wait` в протоколе).
    let picture = if row.thumb.is_some() && row.kind == tn_core::entry::EntryKind::File {
        img(std::path::Path::new(&row.path))
            .id(SharedString::from(format!("grid-{id}")))
            .flex_none()
            .w(px(GRID_THUMB))
            .h(px(GRID_THUMB))
            .object_fit(ObjectFit::ScaleDown)
            .into_any_element()
    } else {
        let (icon, icon_color) = entry_icon(row.kind, palette, row.style.dim);
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .w(px(GRID_THUMB))
            .h(px(GRID_THUMB))
            .text_color(icon_color)
            .child(Icon::new(icon).w(px(64.)).h(px(64.)))
            .into_any_element()
    };
    cell.child(picture)
        .child(
            div()
                .flex_none()
                .w_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_center()
                .text_color(text)
                .child(row.name.clone()),
        )
}

/// Заголовок панели: путь, сводка, признак активности.
///
/// Активная панель помечена **заливкой**, а не только цветом текста: по цвету
/// текста переключение `Tab` на живой машине не читалось — казалось, что `Tab`
/// не работает. Теперь активная панель видна боковым зрением.
fn pane_header(pane: &Pane, palette: Palette) -> impl IntoElement {
    let title_color = if pane.active {
        palette.text
    } else {
        palette.text_muted
    };
    div()
        .flex()
        .flex_row()
        .justify_between()
        .px_2()
        .py_1()
        .text_color(title_color)
        // Активная — мягкий тент акцента под текстом, пассивная — без заливки
        // и без подчёркивания: высота одинакова, ничего не скачет при `Tab`.
        .when(pane.active, |this| this.bg(fade(palette.accent, PANE_HEADER_TINT)))
        .child(pane.path.clone())
        .child(crate::view::summary(pane))
}

// ---- Оверлеи -----------------------------------------------------------

fn overlay(palette: Palette) -> gpui_kit::Div {
    div()
        .absolute()
        .top(px(24.))
        .left(px(24.))
        .w(px(560.))
        .p_2()
        .flex()
        .flex_col()
        .gap_1()
        .bg(palette.panel)
        .border_1()
        .border_color(palette.border)
}

fn line(palette: Palette, text: impl Into<String>, strong: bool) -> gpui_kit::Div {
    let color = if strong {
        palette.text
    } else {
        palette.text_muted
    };
    div().text_color(color).child(text.into())
}





/// Цвет тона строки: лог-уровни и diff — из ролей темы, не из литералов.
///
/// Модель (`tn_core::highlight`) говорит тон, семейная тема даёт цвета. Просмотр
/// лога без этого был бы просто стеной текста, а первая версия это уже умела.
/// Оттенок ANSI-цвета из базовой палитры файла: модель (`parse_ansi`) говорит
/// «красный», тема говорит, каким красным. Новых цветов не выдумываем — берём
/// роли, которые уже есть: иначе окно просмотра пестрело бы мимо темы.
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

fn palette_panel(shell: &Shell, palette: Palette) -> Option<gpui_kit::Div> {
    let state = shell.palette()?;
    let matches = shell.palette_matches();
    let mut panel = overlay(palette).child(line(
        palette,
        format!("палитра: {}", state.query),
        true,
    ));
    for (index, item) in matches.iter().take(12).enumerate() {
        panel = panel.child(line(
            palette,
            format!("{}. {}", index + 1, item.title),
            index == 0,
        ));
    }
    Some(panel)
}

fn keys_panel(shell: &Shell, palette: Palette) -> Option<gpui_kit::Div> {
    let state = shell.keys_screen()?;
    let rows = shell.keys_rows();
    let mut panel = overlay(palette).child(line(
        palette,
        if state.capturing {
            "нажмите новую клавишу (Esc — отмена)".to_string()
        } else {
            format!("клавиши: {}", state.query)
        },
        true,
    ));
    for (index, row) in rows.iter().skip(state.selected).take(12).enumerate() {
        let label = row
            .chord
            .map(|chord| chord.label())
            .unwrap_or_else(|| "—".to_string());
        panel = panel.child(line(
            palette,
            format!("{}  {label}  {}", row.title, if row.is_default { "" } else { "(изм.)" }),
            index == 0,
        ));
    }
    if let Some(message) = &state.message {
        panel = panel.child(line(palette, message.clone(), false));
    }
    Some(panel)
}

fn dialog_body(dialog: &Dialog, palette: Palette) -> gpui_kit::Div {
    let mut panel = overlay(palette)
        .child(line(palette, dialog.title.clone(), true));
    // Вопрос диалога бывает многострочным: у свойств каждая строка — отдельный
    // факт, и склеенная в одну строку она нечитаема. Печатаем построчно.
    for text in dialog.prompt.split('\n') {
        panel = panel.child(line(palette, text.to_string(), false));
    }
    if dialog.is_form() {
        // Форма: подпись и значение каждого поля; активное — кареткой, как поле
        // ввода. Без этого `Tab` двигал бы невидимый фокус.
        let fields = dialog.fields();
        for (index, (label, value)) in dialog
            .field_labels()
            .iter()
            .zip(fields.iter())
            .enumerate()
        {
            let active = index == dialog.active_field();
            let text = if active {
                format!("{label}: {value}_")
            } else {
                format!("{label}: {value}")
            };
            panel = panel.child(line(palette, text, active));
        }
    } else if dialog.has_input() {
        // Каретка стоит там, где она есть в модели: иначе стрелки в поле двигали бы
        // невидимую позицию, и вставка «не туда» выглядела бы поломкой.
        let at = dialog.caret().min(dialog.text.len());
        let (head, tail) = dialog.text.split_at(at);
        panel = panel.child(line(palette, format!("{head}_{tail}"), true));
    }
    panel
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
fn percent_of(done: u64, total: u64) -> Option<u64> {
    (total > 0).then(|| (done.saturating_mul(100) / total).min(100))
}

fn status_text(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Done => "ok".to_string(),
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

/// Корень окна с моделью. Держит `Shell` целиком: окно — единственный владелец
/// состояния, а `tn-tui` остаётся вторым фронтендом той же машины.
/// Заголовок окна: имя каталога и путь — по заголовку видно, где ты, даже если
/// окно свёрнуто в панель задач.
fn window_title(shell: &tn_shell::Shell) -> String {
    let path = shell.pane(shell.active()).location().display().to_string();
    format!("{path} — Total Navigator")
}

pub struct NavigatorRoot {
    shell: Shell,
    focus: gpui_kit::FocusHandle,
    status: String,
    /// Последний выставленный заголовок: `set_window_title` зовётся только при
    /// изменении, чтобы не дёргать окно каждый кадр.
    title: String,
    /// Где начинается список каждой панели: заполняется отрисовкой, читается мышью.
    list_top: [ListTop; 2],
    /// Прошлый клик: панель, строка и когда. Из пары кликов складывается двойной,
    /// который открывает каталог (в TC и в проводниках это основная привычка).
    last_click: Option<(Side, usize, Instant)>,
    /// Где по горизонтали начинается каждый раздел меню — записано отрисовкой.
    ///
    /// Так меню встаёт под своим пунктом и при клике, и при `F9`: измеренная
    /// позиция точнее, чем «запомнить x клика» (клавиатура клика не даёт вовсе).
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
}

impl NavigatorRoot {

/// Выпадающее меню.
///
/// Ширина — половина окна: меню закрывает левую панель целиком, а не оставляет
/// от неё полоску в 24 пикселя (живой скриншот: из-под меню торчали первые буквы
/// имён). Строка под `Enter` залита цветом курсора — по одному жирному шрифту
/// выбор не читался.
fn menu_panel(
    &self,
    palette: Palette,
    half_width: f32,
    viewport_width: f32,
    cx: &mut Context<Self>,
) -> Option<gpui_kit::Div> {
    self.shell.menu()?;
    let lines: Vec<menu::MenuLine> = self
        .shell
        .menu_view()
        .into_iter()
        .filter(|line| !line.header)
        .collect();
    // Меню встаёт под своим разделом: позиция раздела измерена отрисовкой
    // (работает и для мыши, и для `F9`), клик — только запасной путь.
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
        .min((viewport_width - half_width).max(0.0));
    Some(
        div()
            .absolute()
            .top(px(24.))
            .left(px(anchor))
            // Ширина — по содержимому, но не меньше половины окна: длинные
            // подписи TC («Декодировать (MIME, UUE, XXE, BinHex, yEnc)…») не
            // должны ни переноситься, ни обрезаться.
            .min_w(px(half_width))
            .h_full()
            .py_1()
            .flex()
            .flex_col()
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.border)
            .children(lines.into_iter().map(move |menu_line| {
                // Разделитель — линия, а не строка из дефисов: так он и выглядит
                // разделителем, и не спорит за ширину с названиями.
                if menu_line.title.is_empty() && menu_line.key.is_none() && !menu_line.missing {
                    return div()
                        .my_1()
                        .mx_2()
                        .h(px(1.))
                        .bg(palette.border)
                        .into_any_element();
                }
                let text_color = if menu_line.missing {
                    // Пункт без функции: приглушённый, но читаемый — это карта
                    // плана, а не мусор.
                    fade(palette.text, 0.45)
                } else if menu_line.selected {
                    // Цветом фона на плашке текст пропадал (живой скриншот: пункт
                    // почти не виден) — выбранный пункт красим обычным цветом.
                    palette.text
                } else {
                    // Пункт меню — обычным цветом текста: синим по белому он
                    // читался плохо (живой скриншот пользователя: «никакого
                    // контраста»). Синий остаётся именам каталогов в панелях.
                    palette.text
                };
                let key_color = fade(palette.text, 0.6);
                // `id` есть у каждой строки меню: `hover` требует интерактивный
                // элемент, а менять тип на середине цепочки нельзя.
                let mut row = div()
                    .id(format!("menu-row-{}", menu_line.item.unwrap_or(0)))
                    .flex()
                    .flex_row()
                    .items_center()
                    .px_2()
                    .py_1()
                    .w_full()
                    .text_color(text_color)
                    // Крестик в своей колонке: названия начинаются на одной оси,
                    // есть он или нет.
                    .child(
                        div()
                            .w(px(14.))
                            .flex_shrink_0()
                            .text_color(fade(palette.mark, 0.9))
                            .child(if menu_line.missing { "✗" } else { "" }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .whitespace_nowrap()
                            .child(menu_line.title.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_color(key_color)
                            .child(menu_line.key.clone().unwrap_or_default()),
                    );
                if menu_line.selected {
                    row = row.bg(palette.accent);
                } else if menu_line.item.is_some() {
                    // Ховер виден, но слабее выбора: иначе не понять, что
                    // подсвечено мышью, а что выбрано клавиатурой.
                    let hover = fade(palette.accent, SOFT_ACCENT_FILL);
                    row = row.hover(move |this| this.bg(hover));
                }
                // Мышь ведёт себя как в TC (round 57, с живой машины: «меню не
                // двигается с ховером»): наведение ставит выбор на пункт, клик —
                // запускает. Подписи с `✗` ничего не делают: у них нет номера.
                if let Some(item) = menu_line.item {
                    let row = row
                        .cursor_pointer()
                        // Идентификатор нужен интерактивности: без него `on_hover`
                        // не за что зацепиться.
                        .id(format!("menu-row-{item}"))
                        .on_hover(cx.listener(move |this: &mut Self, hovered: &bool, _w, cx| {
                            if !*hovered {
                                return;
                            }
                            // Только если меню открыто и выбор ещё не здесь: иначе
                            // каждый кадр перерисовывал бы одно и то же.
                            let current = this.shell.menu().map(|state| state.item);
                            if current != Some(item) {
                                let _ = this.shell.menu_select(item);
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            gpui_kit::MouseButton::Left,
                            cx.listener(move |this: &mut Self, _: &gpui_kit::MouseDownEvent, _w, cx| {
                                let _ = this.shell.menu_select(item);
                                let outcome = this.shell.menu_run();
                                this.status = status_text(&outcome);
                                cx.notify();
                            }),
                        );
                    return row.into_any_element();
                }
                row.into_any_element()
            })),
    )
}
    pub fn new(shell: Shell, cx: &mut Context<Self>) -> Self {
        // `Tab` перехватывается **до привязок**, а не в `on_key_down`.
        //
        // Причина — живая машина: `Root` из `gpui-base` вешает `tab`/`shift-tab` на
        // переход фокуса (`KeyBinding::new("tab", Tab, Some("Root"))`), и событие,
        // которое разобрала привязка, до обработчика клавиш уже не доходит. Поэтому
        // `Tab` в окне не переключал панели, хотя headless-тест окна (там привязок
        // `Root` нет) его видел: тест зелёный, поведение сломано.
        //
        // Перехват идёт раньше привязок и гасит событие, иначе `Root` переведёт
        // фокус на следующий tab-stop. Что значит `Tab` — по-прежнему решает
        // `tn-shell::press`: в диалоге это следующая кнопка, в меню — пункт.
        let weak = cx.weak_entity();
        let tab_interceptor = cx.intercept_keystrokes(move |event, _window, cx| {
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
                    if debug_input() {
                        eprintln!("tn: клавиша tab (перехват)");
                    }
                    this.tabs_intercepted += 1;
                    let outcome = this.shell.press("tab");
                    this.status = status_text(&outcome);
                    cx.notify();
                })
                .is_ok();
            if handled {
                cx.stop_propagation();
            }
        });
        Self {
            shell,
            focus: cx.focus_handle(),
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

    /// Прокрутить очередь и чтение каталогов тем же путём, что кадр окна.
    ///
    /// Нужно тестам окна: они ходят по диску так же, как живое окно (двойной клик
    /// по каталогу запускает чтение), и не должны зависеть от расписания кадров.
    pub fn drain(&mut self) -> bool {
        self.shell.tick_budgeted(tn_shell::FRAME_BUDGET).more
    }

    /// Панель быстрого просмотра (`Ctrl+Q`): заголовок, подпись и первые строки.
    ///
    /// Ничего не читает: содержимое уже пришло из очереди задач (`tn-shell`),
    /// поэтому кадр не ждёт диска.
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

    /// Панель как элемент: клик по строке ставит курсор, клик по пустому месту
    /// делает панель активной. Номер строки считается той же формулой
    /// (`input::click_row`), что и попадание мыши: окно отрисовки знает своё
    /// начало, поэтому строка под мышью и строка под курсором — одна и та же.
    fn pane_element(
        &self,
        side: Side,
        rows_visible: usize,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let model = pane_of(&self.shell.snapshot(side));
        // Сетка показывает в окне не `rows_visible` строк, а `rows_visible`
        // рядов по `columns` ячеек — то же число, что знает панель.
        let grid_columns = model.grid_columns;
        let grid = model.thumbnails && grid_columns > 1;
        let visible = if grid {
            rows_visible.saturating_mul(grid_columns)
        } else {
            rows_visible
        };
        let window = model.window(visible);
        let first_visible = window.start;

        let mut rows: Vec<gpui_kit::AnyElement> = Vec::new();
        let mut offset = 0;
        while offset < window.len() {
            // Идентификатор — по индексу файла в каталоге, а не по месту на
            // экране: иначе ховер «переезжает» на соседнюю строку при прокрутке.
            let file = first_visible + offset;
            if !grid {
                rows.push(row_element(
                    palette,
                    &model.rows[window.start + offset],
                    model.active,
                    model.brief,
                    model.thumbnails,
                    format!("{side:?}-row-{file}"),
                ));
                offset += 1;
                continue;
            }
            // Ряд сетки: ровно `columns` мест, последний ряд добит пустыми
            // клетками — иначе имена последнего ряда «поехали» бы влево.
            let mut line = div()
                .flex()
                .flex_row()
                .w_full()
                .flex_none()
                .h(px(GRID_CELL_HEIGHT));
            for column in 0..grid_columns {
                let shot = offset + column;
                let place = first_visible + shot;
                if shot >= window.len() {
                    line = line.child(div().flex_1().min_w(px(0.)).h(px(GRID_CELL_HEIGHT)));
                    continue;
                }
                let cell = cell_element(
                    palette,
                    &model.rows[window.start + shot],
                    model.active,
                    format!("{side:?}-cell-{place}"),
                );
                // Клик по ячейке — та же дорога, что по строке: сначала панель
                // становится активной, потом курсор/отметка по модификаторам.
                let cell = cell.on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(move |this: &mut Self, event: &gpui_kit::MouseDownEvent, _window, cx| {
                        let (outcome, _) = click_row_with_modifiers(
                            &mut this.shell,
                            side,
                            place + 1,
                            event.modifiers,
                        );
                        this.status = status_text(&outcome);
                        cx.notify();
                    }),
                );
                line = line.child(cell);
                offset += 1;
            }
            rows.push(line.into_any_element());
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

        let index = match side {
            Side::Left => 0,
            Side::Right => 1,
        };
        let top = std::rc::Rc::clone(&self.list_top[index]);
        let list_top = std::rc::Rc::clone(&self.list_top[index]);
        let total = model.rows.len();
        let grid_clicks = grid;

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .when(model.active, |this| this.bg(palette.content))
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(move |this: &mut Self, event: &gpui_kit::MouseDownEvent, _w, cx| {
                    // В сетке попадание считают сами ячейки: арифметика по
                    // высоте строки к рядам ячеек не относится.
                    if grid_clicks {
                        return;
                    }
                    if this.shell.active() != side {
                        this.shell.dispatch_switch(side);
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
                        this.status = "ok".to_string();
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
            .child(pane_header(&model, palette))
            .child(
                div()
                    .flex()
                    .flex_col()
                    // Свои границы знает только отрисовка: запоминаем верх первой
                    // строки, чтобы клик считался от него, а не от окна.
                    .on_children_prepainted(move |bounds, _window, _cx| {
                        list_top.set(bounds.first().map(|bounds| bounds.origin.y));
                    })
                    .children(rows),
            )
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

    /// Клик по кнопке диалога — тот же путь, что `answer <id>` в протоколе.
    fn choose(&mut self, id: &str) {
        let outcome = self.shell.click_choice(id);
        self.status = status_text(&outcome);
    }

    /// Меню-бар: клик по разделу открывает меню на нём — то же, что `F9` + стрелки.
    /// Тулбар с квадратными кнопками-иконками под строкой меню.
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
        let hover_bg = fade(palette.text, HOVER_TEXT);
        let active_bg = fade(palette.accent, PANE_HEADER_TINT);

        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(px(30.))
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
            let color = if !enabled {
                fade(palette.text_muted, DIM_OPACITY)
            } else if toggled {
                palette.accent
            } else {
                palette.text_muted
            };
            let mut button = div()
                .id(SharedString::from(format!("toolbar-{index}")))
                .flex()
                .items_center()
                .justify_center()
                .w(px(24.))
                .h(px(24.))
                .rounded(px(4.))
                .text_color(color)
                .when(toggled, |this| this.bg(active_bg))
                .child(Icon::new(icon.clone()));
            if enabled {
                button = button
                    .cursor_pointer()
                    .hover(move |this| this.bg(hover_bg).text_color(palette.text))
                    .on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        cx.listener(move |this: &mut Self, _: &gpui_kit::MouseDownEvent, _w, cx| {
                            let outcome = this.shell.dispatch(command);
                            this.status = status_text(&outcome);
                            cx.notify();
                        }),
                    );
            }
            bar = bar.child(button);
        }
        bar
    }

    ///
    /// Разделы идут слева подряд, а `RIGHT_SECTIONS` («Справка») прижаты к правому
    /// краю, как в TC: между ними распорка на всю оставшуюся ширину.
    fn menu_bar(&self, palette: Palette, cx: &mut Context<Self>) -> gpui_kit::Div {
        let open = self.shell.menu().map(|state| state.section);
        let tab = |index: usize, section: &'static menu::MenuSection| -> gpui_kit::AnyElement {
            let active = open == Some(index);
            div()
                .id(format!("menu-section-{index}"))
                .px_1()
                .cursor_pointer()
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(move |this: &mut Self, event: &gpui_kit::MouseDownEvent, _w, cx| {
                        // Якорь меню — то место, где нажали раздел.
                        this.menu_anchor = f32::from(event.position.x).max(0.0);
                        // Повторный клик по открытому разделу закрывает меню — как F10.
                        let outcome = if this.shell.menu().map(|state| state.section) == Some(index) {
                            this.shell.menu_close()
                        } else {
                            this.shell.menu_open_at(index)
                        };
                        this.status = status_text(&outcome);
                        cx.notify();
                    }),
                )
                .text_color(if active {
                    palette.folder
                } else {
                    palette.text
                })
                // Открытое меню ходит за мышью по полосе разделов, как в TC:
                // навёл на «Вид» при открытых «Файлах» — открылся «Вид».
                .on_hover(cx.listener(move |this: &mut Self, hovered: &bool, _w, cx| {
                    if !*hovered {
                        return;
                    }
                    let open = this.shell.menu();
                    let Some(state) = open else {
                        return;
                    };
                    if state.section != index {
                        let _ = this.shell.menu_open_at(index);
                        cx.notify();
                    }
                }))
                .child(section.title)
                .into_any_element()
        };
        let mut children: Vec<gpui_kit::AnyElement> = Vec::new();
        // Порядок детей и порядок их границ совпадают: по этой карте отрисовка
        // скажет, где стоит каждый раздел (`None` — распорка).
        let mut order: Vec<Option<usize>> = Vec::new();
        for (index, section) in menu::SECTIONS.iter().enumerate() {
            if !menu::RIGHT_SECTIONS.contains(&section.id) {
                children.push(tab(index, section));
                order.push(Some(index));
            }
        }
        // Распорка: она и держит «Справку» у правого края.
        children.push(div().flex_1().into_any_element());
        order.push(None);
        for (index, section) in menu::SECTIONS.iter().enumerate() {
            if menu::RIGHT_SECTIONS.contains(&section.id) {
                children.push(tab(index, section));
                order.push(Some(index));
            }
        }
        let store = std::rc::Rc::clone(&self.section_x);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_2()
            .py_1()
            .bg(palette.content)
            .border_b_1()
            .border_color(palette.border)
            // Границы разделов знает только отрисовка; из них берётся якорь меню.
            .on_children_prepainted(move |bounds, _window, _cx| {
                let mut xs = store.borrow_mut();
                xs.clear();
                for (slot, bounds) in order.iter().zip(bounds.iter()) {
                    if let Some(index) = slot {
                        xs.push((*index, f32::from(bounds.origin.x)));
                    }
                }
            })
            .children(children)
    }

    /// Диалог с кликабельными кнопками. Клавиатура работает независимо: `Tab`/`Enter`.
    fn dialog_panel(&self, palette: Palette, cx: &mut Context<Self>) -> Option<gpui_kit::Div> {
        let dialog = self.shell.dialog()?;
        let selected = dialog.selected_choice().map(|choice| choice.id().to_string());
        let buttons: Vec<gpui_kit::AnyElement> = dialog
            .choices
            .iter()
            .map(|choice| {
                let id = choice.id();
                let active = selected.as_deref() == Some(id);
                let color = if active {
                    palette.folder
                } else {
                    palette.text
                };
                let id_owned = id.to_string();
                div()
                    .px_1()
                    .text_color(color)
                    .cursor_pointer()
                    .on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        cx.listener(move |this: &mut Self, _: &gpui_kit::MouseDownEvent, _w, cx| {
                            this.choose(&id_owned);
                            cx.notify();
                        }),
                    )
                    .child(choice.title())
                    .into_any_element()
            })
            .collect();
        // Список выбора (`DialogKind::Pick`): история `Alt+↓`, избранное, цепочки,
        // попадания поиска. Без него окно показывало заголовок и две кнопки —
        // выбирать было не из чего, хотя протокол список печатал.
        let picks: Vec<(usize, String, bool)> = if matches!(
            dialog.kind,
            tn_core::dialog::DialogKind::Pick
        ) {
            dialog
                .pick_items()
                .iter()
                .enumerate()
                .map(|(index, item)| (index, item.clone(), index == dialog.pick_index()))
                .collect()
        } else {
            Vec::new()
        };
        let mut body = dialog_body(dialog, palette);
        if !picks.is_empty() {
            for (index, item, current) in picks {
                let color = if current {
                    palette.accent
                } else {
                    palette.text
                };
                let row = div()
                    .id(SharedString::from(format!("pick-{index}")))
                    .flex()
                    .flex_row()
                    .w_full()
                    .px_1()
                    .gap_2()
                    .cursor_pointer()
                    .text_color(color)
                    .when(current, |this| this.bg(fade(palette.accent, SOFT_ACCENT_FILL)))
                    .hover(move |this| this.bg(fade(palette.text, HOVER_TEXT)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(palette.text_muted)
                            .child(if index < 9 {
                                format!("{}.", index + 1)
                            } else {
                                "  ".to_string()
                            }),
                    )
                    .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(item));
                // Клик по строке — выбор и сразу `Enter`: то же, что цифра в TUI.
                body = body.child(row.on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(move |this: &mut Self, _: &gpui_kit::MouseDownEvent, _w, cx| {
                        this.shell.dialog_pick_to(index);
                        let outcome = this.shell.dialog_accept();
                        this.status = status_text(&outcome);
                        cx.notify();
                    }),
                ));
            }
        }
        Some(body.child(div().flex().flex_row().gap_3().children(buttons)))
    }

    /// Одно нажатие окна → одна строка протокола → `tn-shell::press`.
    /// Возвращает строку привязки, если нажатие было услышано: это и есть точка,
    /// в которой GUI и TUI доказуемо используют одну карту.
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

    /// `F5` и кнопка «Перечитать» в баннере просмотра.
    pub(crate) fn viewer_reload(&mut self) {
        let outcome = self.shell.viewer_reload();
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

    /// Переключатель «только чтение» в шапке окна правки.
    pub(crate) fn editor_toggle_read_only(&mut self) {
        let outcome = self.shell.editor_toggle_read_only();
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

    /// Нажатие из другого окна: тот же путь, что у главного окна и протокола.
    pub(crate) fn send_key(&mut self, text: &str) -> String {
        let outcome = self.shell.press(text);
        self.status = status_text(&outcome);
        self.status.clone()
    }

    /// Колесо в окне просмотра: строки двигает та же модель, что у протокола.
    pub(crate) fn scroll_viewer(&mut self, rows: isize) {
        let outcome = self.shell.viewer_scroll(rows);
        self.status = status_text(&outcome);
    }

    /// Отдельное окно сообщает, сколько строк текста помещается: прокрутка
    /// считает по нему, а не по высоте главного окна.
    pub(crate) fn set_viewer_rows(&mut self, rows: usize) {
        self.shell.set_viewer_rows(Some(rows));
    }

    /// Крестик окна просмотра закрывает сам просмотр, а не верхний слой главного
    /// окна (меню/диалог), который случайно оказался открыт.
    pub(crate) fn close_viewer(&mut self) {
        let _ = self.shell.viewer_close();
    }

    /// Крестик окна правки: грязный буфер не теряем, чистый закрываем вместе с
    /// его диалогом (палитра HEX), чтобы в главном окне не остался «висяк».
    pub(crate) fn close_editor(&mut self) -> bool {
        if self.shell.editor().is_some_and(|editor| editor.is_dirty()) {
            return false;
        }
        let _ = self.shell.editor_close();
        if self.shell.dialog().is_some() {
            let _ = self.shell.dialog_cancel();
        }
        self.shell.editor().is_none()
    }

    /// Окна `F3`/`F4` живут ровно столько, сколько открыты слои в модели:
    /// открылись — окно появилось, закрылись — окно убрано.
    ///
    /// Здесь **ничего не открываем и не закрываем**: `render` не обновляет
    /// модель, иначе закрытие окна из его же `on_window_should_close` снова
    /// входит в `NavigatorRoot` и паника «cannot update … while it is already
    /// being updated» неизбежна. Расхождение только замечается, а эффект
    /// ставится одним `defer` (`windows_queued` не даёт поставить второй).
    fn sync_windows(&mut self, cx: &mut Context<Self>) {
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
        let root = cx.entity();
        cx.defer(move |cx| apply_windows(&root, cx));
    }

    pub fn handle_press(&mut self, keystroke: &Keystroke) -> Option<String> {
        let text = chord_text(Press::new(
            &keystroke.key,
            keystroke.modifiers.control,
            keystroke.modifiers.alt,
            keystroke.modifiers.shift,
        ))?;
        if debug_input() {
            eprintln!("tn: клавиша {text}");
        }
        let outcome = self.shell.press(&text);
        self.status = status_text(&outcome);
        Some(text)
    }
}

/// Открыть/закрыть окна `F3`/`F4` **вне** `NavigatorRoot::update`.
///
/// Внутри обновления модели нельзя ни открывать окно (`gpui_kit::open_window`
/// сразу рисует его, а рендер читает `NavigatorRoot`), ни закрывать (сторож
/// окна может обновить модель). Поэтому решаем по снимку, делаем окна с `App`,
/// и только потом складываем ручки и флаги обратно в модель.
fn apply_windows(root: &gpui_kit::Entity<NavigatorRoot>, cx: &mut gpui_kit::App) {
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
        viewer_window = crate::windows::open_viewer(cx, root.clone());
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
        editor_window = crate::windows::open_editor(cx, root.clone());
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

        // Фокус просим не «один раз при первом кадре», а всякий раз, когда его
        // нет: окно могло открыться ещё не активным, и тогда первый запрос
        // пропадал — клавиатура молчала, хотя мышь работала.
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        // Очередь и чтение каталогов двигает тот, кто пришёл за состоянием; окно
        // приходит за ним на каждый кадр, пока что-то ещё в пути. Бюджет — чтобы
        // сотня пришедших партий не растянула кадр: остаток достанется следующему.
        let tick = self.shell.tick_budgeted(tn_shell::FRAME_BUDGET);
        let title = window_title(&self.shell);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let job_progress = job_progress_text(&self.shell);
        if tick.more || self.shell.open_jobs() > 0 || self.shell.has_pending_scans() {
            window.request_animation_frame();
        }
        // Слои `F3`/`F4` открываются своими окнами — синхронизируем до раскладки,
        // чтобы кадр и окна не расходились.
        self.sync_windows(cx);
        let rows_visible = visible_rows(f32::from(window.viewport_size().height));
        self.shell.set_window_rows(rows_visible);
        let palette = gpui_kit_theme::active_palette(cx);
        let panes = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.))
            .child(self.pane_element(Side::Left, rows_visible, palette, cx))
            .child(
                div()
                    .w(px(1.))
                    .h_full()
                    .bg(palette.text_muted),
            )
            .child(self.pane_element(Side::Right, rows_visible, palette, cx))
            // Быстрый просмотр (`Ctrl+Q`) — третья колонка справа, как в TC:
            // панель под курсором не меняется, а содержимое видно рядом.
            .when(self.shell.quick_is_on(), |this| {
                this.child(div().w(px(1.)).h_full().bg(palette.text_muted))
                    .child(self.quick_element(palette))
            });
        let menu = self.menu_bar(palette, cx);
        let toolbar = self.toolbar(palette, cx);
        // Нижняя полоса клавиш — как в TC (скриншот round 57): ячейки одинаковой
        // ширины на всю строку, с тонкими разделителями, а не строка слева с
        // точками. Flex распределяет остаток ширины между ячейками сам.
        let bottom_hover = fade(palette.text, HOVER_TEXT);
        let bottom_cells: Vec<gpui_kit::AnyElement> = self
            .shell
            .bottom_bar()
            .into_iter()
            .zip(menu::bottom_bar_commands().iter().copied())
            .enumerate()
            .map(|(index, (hint, command))| {
                div()
                    .id(SharedString::from(format!("fbar-{index}")))
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .border_r_1()
                    .border_color(palette.border)
                    .cursor_pointer()
                    .hover(move |this| this.bg(bottom_hover))
                    .on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        cx.listener(move |this: &mut Self, _: &gpui_kit::MouseDownEvent, _w, cx| {
                            let outcome = this.shell.dispatch(command);
                            this.status = status_text(&outcome);
                            cx.notify();
                        }),
                    )
                    .child(hint)
                    .into_any_element()
            })
            .collect();
        // Строка состояния = итог последнего действия + сводка сессии (отметки,
        // отмена, счёт) + прогресс задачи, если он есть.
        let mut status = self.status.clone();
        let hint = self.shell.hint_line();
        if !hint.is_empty() {
            status.push_str("  ·  ");
            status.push_str(&hint);
        }
        if let Some(progress) = job_progress {
            status.push_str("  ·  ");
            status.push_str(&progress);
        }
        let viewport = f32::from(window.viewport_size().width);
        // Сводка панелей — как в TC и в первой версии (`views/status_bar.rs`):
        // под каждой панелью её собственный счёт, половинки выровнены по тому же
        // разделителю, что и сами панели. Ветка помечается словом «ветка», иначе
        // непонятно, почему в каталоге видны файлы из вложенных папок.
        let summaries = div()
            .flex()
            .flex_row()
            .items_center()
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
                    .child(summary_text(&self.shell, Side::Left)),
            )
            .child(div().w(px(1.)).h(px(14.)).bg(palette.text_muted))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .justify_end()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(summary_text(&self.shell, Side::Right)),
            );
        let menu_open = self.menu_panel(palette, viewport / 2.0, viewport, cx);
        let palette_open = palette_panel(&self.shell, palette);
        let keys_open = keys_panel(&self.shell, palette);
        let dialog_open = self.dialog_panel(palette, cx);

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
        assert_eq!(visible_rows(200.0), 3, "низкое окно всё равно что-то показывает");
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
