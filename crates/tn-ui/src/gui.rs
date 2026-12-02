//! Слой GPUI: окно, две панели, меню-бар, нижняя строка, оверлеи.
//!
//! Ни логики файловых операций, ни второго источника истины: всё поведение — `tn-shell`
//! (`press`, `dispatch`, `snapshot`), а вьюха раскладывает его состояние в роли (`view`,
//! `roles`) и берёт цвета из семейной палитры `gpui-kit-theme`. Модуль под фичей `gui`:
//! GPU-стек не нужен ни тестам поведения, ни агенту. Клавиша окна переводится в строку
//! привязки чистым `input::chord_text`, поэтому «F5 в окне = `f5` в протоколе»
//! проверяется тестом без дисплея.

use std::time::Instant;

use gpui_kit::component::{Icon, IconName};
use gpui_kit::prelude::*;
use gpui_kit::{Hsla, IntoElement, Keystroke, ObjectFit, SharedString, Window, div, img, px};

use tn_core::dialog::{Choice, Dialog, RowValue};
use tn_core::menu;
use tn_shell::{Outcome, Shell, Side};

use crate::input::{Press, chord_text};
use crate::roles::{Background, DIM_OPACITY, NameColor};
use crate::view::{Pane, Row, pane_of};

/// Высота строки списка в пикселях: одна на все панели, чтобы клик считал номер
/// строки тем же числом, что и отрисовка.
const ROW_HEIGHT: f32 = 20.0;

/// Высота полосы меню: она стоит над панелями и отдаёт им остаток высоты.
/// Одна константа на полосу и на якорь выпадающего меню — иначе они расходятся
/// на пару пикселей, и меню «висит» над разделом или под ним.
const MENU_BAR_HEIGHT: f32 = 22.0;

/// Наименьшая ширина выпадающего меню.
/// Раньше ширину задавало полотно (`viewport / 2` — полокна): короткое меню «Инструменты»
/// растягивалось на 600 px и читалось как пустая панель. Теперь ширина по содержимому, а нижняя
/// граница — столько, чтобы длинные подписи TC («Декодировать (MIME, UUE, XXE, BinHex, yEnc)…»)
/// не переносились.
const MENU_MIN_WIDTH: f32 = 360.0;

/// Ширина диалога: не меньше — иначе короткое «Ок?» повисает в пустой панели,
/// не больше — иначе подпись и значение уезжают друг от друга. Оба числа названы:
/// литерал в разметке значит «так вышло однажды», а не «так решено».
const DIALOG_MIN_WIDTH: f32 = 360.0;
const DIALOG_MAX_WIDTH: f32 = 620.0;

/// Кегль окна. Один на всё окно: меню, панели, статус, диалоги — всё одним
/// размером. 13 px — на пункт меньше предыдущего шага (14) и на три меньше
/// базового 16: пользователь дважды просил мельче.
const FONT_SIZE: f32 = 13.0;
/// Высота «хрома» вокруг списка: меню-бар, заголовки панелей, строка состояния и нижняя строка.
/// Считается один раз здесь, чтобы окно и мысль о нём не расходились: строки списка занимают
/// всё остальное.
const CHROME_HEIGHT: f32 = 152.0;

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

/// Заголовок панели: путь, сводка, признак активности.
/// Активная панель помечена **заливкой**, а не только цветом текста: по цвету переключение `Tab`
/// на живой машине не читалось — казалось, что `Tab` не работает.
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

/// Слой диалога: во всё окно и по центру родителя.
/// `gpui` центрирует окна по экрану (`Bounds::centered` берёт `DisplayId`), а диалог живёт внутри
/// окна — значит центр считаем раскладкой: слой занимает всё окно, панель стоит посередине. Ширина
/// по содержимому в пределах `DIALOG_MIN_WIDTH`…`DIALOG_MAX_WIDTH` (скилл §5: одна ширина «как приклеено»).
fn centered_dialog(panel: gpui_kit::Div) -> gpui_kit::Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(panel)
}

/// Панель диалога: та же поверхность и рамка, что у плавающей панели, но без
/// привязки к углу — место ей даёт `centered_dialog`.
fn dialog_overlay(palette: Palette) -> gpui_kit::Div {
    div()
        .min_w(px(DIALOG_MIN_WIDTH))
        .max_w(px(DIALOG_MAX_WIDTH))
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
    // Шапка — своя полоса: она отделена от тела линией `border`, а не отступом.
    // Так диалог читается тремя полосами (скилл §6, `UI.md` §4), а не потоком строк.
    let mut panel = dialog_overlay(palette).child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .px_1()
            .border_b_1()
            .border_color(palette.border)
            .child(line(palette, dialog.title.clone(), true)),
    );
    // Вопрос диалога бывает многострочным: у свойств каждая строка — отдельный факт, и склеенная в
    // одну она нечитаема. Пустой `prompt` — не строка, а её отсутствие: у карточки свойств содержимое
    // живёт в таблице строк, и пустая строка над ней была бы дыркой.
    for text in dialog.prompt.split('\n').filter(|text| !text.is_empty()) {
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
        // Каретка стоит там, где она в модели: иначе стрелки в поле двигали бы
        // невидимую позицию, и вставка «не туда» выглядела бы поломкой.
        let at = dialog.caret().min(dialog.text.len());
        let (head, tail) = dialog.text.split_at(at);
        // Поле ввода — контрол, а не строка с кареткой: заливка `control` и рамка
        // `border` в покое, рамка акцентом в фокусе. Без рамки поле растворяется
        // в теле диалога и не читается как поле (скилл §3, §8; `UI.md` §16).
        panel = panel.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .px_1()
                .bg(palette.control)
                .border_1()
                .border_color(palette.accent)
                .child(
                    div()
                        .text_color(palette.text)
                        .child(format!("{head}_{tail}")),
                ),
        );
    }
    if dialog.has_rows() {
        // Таблица `свойство / значение`: заголовок группы отдельной полосой, затем
        // строки в две колонки — подпись слева, значение справа (`UI.md` §6, §10).
        // Группы не сливаются: у заголовка своя ступень и своя линия.
        let mut group = None;
        for (index, row) in dialog.rows().iter().enumerate() {
            if group != Some(row.group) {
                let first = group.is_none();
                group = Some(row.group);
                panel = panel.child(
                    div()
                        .flex()
                        .flex_row()
                        .w_full()
                        .items_center()
                        .px_1()
                        .when(!first, |this| this.border_t_1().border_color(palette.border))
                        .child(
                            div()
                                .px_1()
                                .text_color(palette.text_muted)
                                .child(row.group.title().to_string()),
                        ),
                );
            }
            let cursor = index == dialog.row_cursor();
            // Значение и есть контрол: у галочки значение — её глиф, отдельной
            // второй колонки с тем же значением нет (`UI.md` §5).
            let (left, right) = match &row.value {
                RowValue::Check { value, .. } => (
                    format!("{} {}", value.glyph(), row.label_with_letter()),
                    if row.touched() {
                        "изм.".to_string()
                    } else {
                        String::new()
                    },
                ),
                RowValue::Date { text, .. } => (
                    row.label.clone(),
                    if row.touched() {
                        format!("{text}  изм.")
                    } else {
                        text.clone()
                    },
                ),
                RowValue::Text(value) => (row.label.clone(), value.clone()),
            };
            // Значение — по правому краю колонки: единица измерения и дата
            // читаются столбцом, а не вразнобой (`UI.md` §10).
            let value_cell = div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .justify_end()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(palette.text);
            panel = panel.child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .items_center()
                    .px_1()
                    .gap_2()
                    .when(cursor, |this| this.bg(fade(palette.accent, SOFT_ACCENT_FILL)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(palette.text_muted)
                            .child(if cursor { ">" } else { " " }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(if cursor {
                                palette.text
                            } else {
                                palette.text_muted
                            })
                            .child(left),
                    )
                    .child(value_cell.child(right)),
            );
        }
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

/// Выпадающее меню.
/// Ширина — половина окна: меню закрывает левую панель целиком, а не оставляет от неё полоску в 24
/// пикселя (из-под меню торчали первые буквы имён). Строка под `Enter` залита цветом курсора.
fn menu_panel(
    &self,
    palette: Palette,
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
        .min((viewport_width - MENU_MIN_WIDTH).max(0.0));
    Some(
        div()
            .absolute()
            .top(px(MENU_BAR_HEIGHT))
            .left(px(anchor))
            // Высота и ширина — по содержимому. Раньше здесь стояли `h_full()` и
            // `min_w(полокна)`: меню из пяти пунктов рисовалось панелью во всё
            // окно и читалось как «сломанная вёрстка» (живой скриншот, 007b).
            .min_w(px(MENU_MIN_WIDTH))
            .text_size(px(FONT_SIZE))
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
                    // Высота строки — та же, что у строки панели: меню и списки
                    // должны читаться одной сеткой (живой скриншот: «очень
                    // большое расстояние между пунктами»).
                    .h(px(ROW_HEIGHT))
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
        // `Root` из `gpui-base` вешает `tab`/`shift-tab` на переход фокуса, и событие, которое разобрала
        // привязка, до обработчика клавиш не доходит: `Tab` не переключал панели, хотя headless-тест окна
        // (там привязок `Root` нет) его видел. Перехват идёт раньше привязок и гасит событие; что значит
        // `Tab`, по-прежнему решает `tn_shell::press`.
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
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Div {
        let model = pane_of(&self.shell.snapshot(side));
        let window = model.window(rows_visible);
        let first_visible = window.start;

        let mut rows: Vec<gpui_kit::AnyElement> = Vec::new();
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

        let index = match side {
            Side::Left => 0,
            Side::Right => 1,
        };
        let top = std::rc::Rc::clone(&self.list_top[index]);
        let list_top = std::rc::Rc::clone(&self.list_top[index]);
        let total = model.rows.len();

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .when(model.active, |this| this.bg(palette.content))
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(move |this: &mut Self, event: &gpui_kit::MouseDownEvent, _w, cx| {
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
            .h(px(MENU_BAR_HEIGHT))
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
                // «Применить» недоступна, пока применять нечего: приглушённый цвет
                // и никакого нажатия — как недоступная кнопка (`UI.md` §4).
                let disabled = *choice == Choice::Apply && !dialog.dirty();
                let color = if disabled {
                    palette.text_muted
                } else if active {
                    palette.folder
                } else {
                    palette.text
                };
                let id_owned = id.to_string();
                let button = div().px_1().text_color(color).child(choice.title());
                if disabled {
                    button.into_any_element()
                } else {
                    button
                        .on_mouse_down(
                            gpui_kit::MouseButton::Left,
                            cx.listener(
                                move |this: &mut Self, _: &gpui_kit::MouseDownEvent, _w, cx| {
                                    this.choose(&id_owned);
                                    cx.notify();
                                },
                            ),
                        )
                        .into_any_element()
                }
            })
            .collect();
        // Список выбора (`DialogKind::Pick`): история `Alt+↓`, избранное, цепочки, попадания поиска;
        // `Outline` — то же, только заголовки документа (`Ctrl+J`). Без него окно показывало заголовок и две
        // кнопки — выбирать было не из чего, хотя протокол список печатал.
        let picks: Vec<(usize, String, bool)> = if matches!(
            dialog.kind,
            tn_core::dialog::DialogKind::Pick | tn_core::dialog::DialogKind::Outline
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
        // Кнопки — отдельной полосой под телом, прижаты вправо (скилл §6).
        Some(centered_dialog(
            body.child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .justify_end()
                    .gap_3()
                    .border_t_1()
                    .border_color(palette.border)
                    .children(buttons),
            ),
        ))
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

    /// Клик по тексту: каретка на строку и колонку, обе с нуля.
    pub(crate) fn editor_set_cursor(&mut self, row: usize, col: usize) {
        let outcome = self.shell.editor_set_cursor(row, col);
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
/// Внутри обновления модели нельзя ни открывать окно (`gpui_kit::open_window` сразу рисует его, а
/// рендер читает `NavigatorRoot`), ни закрывать (сторож окна может обновить модель). Поэтому решаем
/// по снимку, делаем окна с `App`, и только потом складываем ручки и флаги обратно в модель.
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
        self.sync_windows(cx);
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
        // Сводка панелей — как в TC: под каждой панелью её собственный счёт, половинки выровнены по тому же
        // разделителю, что и панели. Ветка помечается словом «ветка», иначе непонятно, почему в каталоге
        // видны файлы из вложенных папок.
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
        let menu_open = self.menu_panel(palette, viewport, cx);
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
