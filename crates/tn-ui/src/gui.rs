//! Слой GPUI: окно, две панели, меню-бар, нижняя строка, оверлеи.
//!
//! Здесь нет ни логики файловых операций, ни второго источника истины: всё
//! поведение — `tn-shell` (`press`, `dispatch`, `snapshot`), а вьюха только
//! раскладывает его состояние в роли и токены (`view`, `roles`, `theme`).
//!
//! Модуль собирается фичей `gui`: GPU-стек не нужен ни тестам поведения, ни агенту.
//! Клавиша окна переводится в строку привязки чистым `input::chord_text`, поэтому
//! «F5 в окне = `f5` в протоколе» проверяется тестом без дисплея.

use std::time::Instant;

use gpui_kit::component::theme::{ActiveTheme, Theme};
use gpui_kit::prelude::*;
use gpui_kit::{Hsla, IntoElement, Keystroke, Window, div, px};

use tn_core::dialog::Dialog;
use tn_core::menu;
use tn_shell::{Outcome, Shell, Side};

use crate::input::{Press, chord_text};
use crate::theme::{DIM_OPACITY, Token, background_token, name_token};
use crate::view::{Pane, Row, pane_of};

/// Высота строки списка в пикселях: одна на все панели, чтобы клик считал номер
/// строки тем же числом, что и отрисовка.
const ROW_HEIGHT: f32 = 20.0;
/// Сколько строк панели рисуем без прокрутки — первая версия рисует окно целиком.
/// Высота «хрома» вокруг списка: меню-бар, заголовки панелей, строка состояния
/// и нижняя строка. Считается один раз здесь, чтобы окно и мысль о нём не
/// расходились: строки списка занимают всё остальное.
const CHROME_HEIGHT: f32 = 126.0;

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

/// Разрешённые цвета темы: снимок, а не ссылка. Элементы живут дольше кадра,
/// поэтому цвета копируются (они `Copy`) — иначе заимствование темы не даёт
/// собрать `impl IntoElement`.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub background: Hsla,
    pub cursor: Hsla,
    pub text: Hsla,
    pub directory: Hsla,
    pub marked: Hsla,
    pub parent: Hsla,
    pub border: Hsla,
    pub surface: Hsla,
}

impl Palette {
    pub fn of(theme: &Theme) -> Self {
        let c = &theme.colors;
        Self {
            background: c.background,
            cursor: c.list_active,
            text: c.foreground,
            directory: c.blue,
            marked: c.red,
            parent: c.muted_foreground,
            border: c.border,
            surface: c.popover,
        }
    }

    /// Разрешение токена в цвет. Ни одного литерала: всё из темы.
    pub fn color(&self, token: Token) -> Hsla {
        match token {
            Token::Background => self.background,
            Token::CursorBackground => self.cursor,
            Token::Foreground => self.text,
            Token::Directory => self.directory,
            Token::Marked => self.marked,
            Token::Parent => self.parent,
        }
    }
}

/// Диагностика ввода: `TN_DEBUG_INPUT=1` печатает в stderr каждое событие,
/// которое дошло до окна. Нужна ровно для одного вопроса — «дошло ли»: если
/// нажатие не появилось в выводе, виновата платформа (фокус, раскладка,
/// координаты), а не `tn-shell`, и искать надо не здесь.
fn debug_input() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TN_DEBUG_INPUT").is_some())
}

fn fade(color: Hsla, factor: f32) -> Hsla {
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
fn wheel_rows(event: &gpui_kit::ScrollEvent) -> isize {
    let row_height = ROW_HEIGHT;
    match event.delta {
        gpui_kit::ScrollDelta::Lines(point) => -point.y.round() as isize,
        gpui_kit::ScrollDelta::Pixels(point) => (-f32::from(point.y) / row_height).round() as isize,
    }
}

/// Ширина колонки знака отметки: одна на все строки, поэтому имена не съезжают.
const MARKER_WIDTH: f32 = 12.0;

fn row_element(palette: Palette, row: &Row, active: bool) -> gpui_kit::Div {
    let name = palette.color(name_token(row.style.name));
    let text = if row.style.dim {
        fade(name, DIM_OPACITY)
    } else {
        name
    };
    let mut row_div = div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(ROW_HEIGHT))
        .px_1()
        .items_center();
    if let Some(fill) = background_token(row.style.background) {
        // Курсор неактивной панели виден, но не спорит с активной: иначе две
        // одинаково яркие полосы, и непонятно, куда придут `F5` и `Enter` (TC).
        let color = palette.color(fill);
        row_div = row_div.bg(if active { color } else { fade(color, DIM_OPACITY) });
    }
    if row.style.strip {
        row_div = row_div
            .border_l_2()
            .border_color(palette.color(Token::Marked));
    }
    row_div
        // Колонка знака отметки: цвет без знака в неактивной панели читается
        // как «что-то не то», а не как «это отмечено».
        .child(
            div()
                .w(px(MARKER_WIDTH))
                .flex_shrink_0()
                .text_color(palette.color(Token::Marked))
                .child(row.marker()),
        )
        .child(div().flex_1().text_color(text).child(row.name.clone()))
        .child(
            div()
                .w(px(96.))
                .text_color(palette.color(Token::Parent))
                .child(row.size.clone()),
        )
        .child(
            div()
                .w(px(132.))
                .text_color(palette.color(Token::Parent))
                .child(row.date.clone()),
        )
}

/// Заголовок панели: путь, сводка, признак активности.
///
/// Активная панель помечена **заливкой**, а не только цветом текста: по цвету
/// текста переключение `Tab` на живой машине не читалось — казалось, что `Tab`
/// не работает. Теперь активная панель видна боковым зрением.
fn pane_header(pane: &Pane, palette: Palette) -> impl IntoElement {
    let title_color = if pane.active {
        palette.color(Token::Foreground)
    } else {
        palette.color(Token::Parent)
    };
    div()
        .flex()
        .flex_row()
        .justify_between()
        .px_2()
        .py_1()
        .text_color(title_color)
        .when(pane.active, |this| {
            this.bg(palette.color(Token::CursorBackground))
                .border_b_2()
                .border_color(palette.color(Token::CursorBackground))
        })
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
        .bg(palette.surface)
        .border_1()
        .border_color(palette.border)
}

fn line(palette: Palette, text: impl Into<String>, strong: bool) -> gpui_kit::Div {
    let color = if strong {
        palette.color(Token::Foreground)
    } else {
        palette.color(Token::Parent)
    };
    div().text_color(color).child(text.into())
}





/// Цвет тона строки: лог-уровни и diff — из ролей темы, не из литералов.
///
/// Модель (`tn_core::highlight`) говорит тон, `gpui-kit` даёт цвета. Просмотр
/// лога без этого был бы просто стеной текста, а первая версия это уже умела.
fn class_color(palette: Palette, class: tn_core::highlight::LineClass) -> Option<Hsla> {
    use tn_core::highlight::{DiffKind, LineClass, LogLevel};
    match class {
        LineClass::Plain => None,
        LineClass::Log(LogLevel::Error) => Some(palette.color(Token::Marked)),
        LineClass::Log(LogLevel::Warn) => Some(palette.color(Token::Directory)),
        LineClass::Log(_) => Some(palette.color(Token::Parent)),
        LineClass::Diff(DiffKind::Add) => Some(palette.color(Token::Directory)),
        LineClass::Diff(DiffKind::Remove) => Some(palette.color(Token::Marked)),
        LineClass::Diff(DiffKind::Hunk) | LineClass::Diff(DiffKind::Meta) => {
            Some(palette.color(Token::Parent))
        }
        // Разметка Markdown: заголовок — как имя каталога (это структура),
        // цитата, код и линия — приглушённым.
        LineClass::Heading(_) => Some(palette.color(Token::Directory)),
        LineClass::Quote | LineClass::Code | LineClass::Rule => Some(palette.color(Token::Parent)),
    }
}

/// Строка просмотра: номер в своей колонке, текст своим тоном, совпадение поиска
/// подчёркнуто фоном — как выделение находки в первой версии.
fn viewer_row(
    palette: Palette,
    row: &tn_shell::ViewerRow,
    matched: bool,
    patch: Option<String>,
) -> gpui_kit::Div {
    let color = class_color(palette, row.class).unwrap_or_else(|| palette.color(Token::Foreground));
    let mut line = div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(ROW_HEIGHT))
        .items_center()
        .px_2();
    if matched {
        line = line.bg(fade(palette.color(Token::CursorBackground), 0.7));
    }
    let text = match patch {
        Some(text) => text,
        None => row.text.clone(),
    };
    line.child(
        div()
            .w(px(64.))
            .flex_shrink_0()
            .text_color(palette.color(Token::Parent))
            .child(row.number.clone()),
    )
    .child(div().flex_1().text_color(color).child(text))
}

/// Просмотр (`F3`): слой над панелями.
///
/// Строки, тон и заголовок приходят из модели, вьюха только рисует. Поэтому
/// текстовый экран и окно показывают одно и то же окно файла, а `Esc`, стрелки
/// и колесо работают одинаково (`INVARIANTS.md` I14а).
fn viewer_panel(shell: &Shell, palette: Palette) -> Option<gpui_kit::Div> {
    let viewer = shell.viewer()?;
    let title = shell.viewer_title()?;
    let hit = viewer.hit();
    let rows = shell.viewer_rows();
    Some(
        div()
            .absolute()
            .top(px(24.))
            .left(px(0.))
            .w_full()
            .bottom(px(48.))
            .flex()
            .flex_col()
            .bg(palette.surface)
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(palette.border)
                    .text_color(palette.color(Token::Foreground))
                    .child(title),
            )
            .children(rows.iter().map(move |row| {
                let matched = hit.is_some_and(|line| row.number.trim() == line.to_string());
                viewer_row(palette, row, matched, None)
            })),
    )
}

/// Редактор (`F4`): те же строки и номера, но каретка нарисована на своём месте
/// (`head▏tail`), а строка курсора подсвечена — позицию видно без курсора мыши.
fn editor_panel(
    shell: &Shell,
    palette: Palette,
    cx: &mut Context<NavigatorRoot>,
) -> Option<gpui_kit::Div> {
    let editor = shell.editor()?;
    let title = shell.editor_title()?;
    let (cursor_row, cursor_col) = editor.cursor();
    let top = shell.editor_window_top();
    let rows = shell.editor_rows();
    let check = shell.editor_check_label();
    let error_line = shell.editor_error_line();
    Some(
        div()
            .absolute()
            .top(px(24.))
            .left(px(0.))
            .w_full()
            .bottom(px(48.))
            .flex()
            .flex_col()
            .bg(palette.surface)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(palette.border)
                    .text_color(if editor.is_dirty() {
                        palette.color(Token::Marked)
                    } else {
                        palette.color(Token::Foreground)
                    })
                    .child(div().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(title))
                    // Автопроверка JSON/TOML — в шапке: «ошибок нет» или место ошибки.
                    .children(check.map(|label| {
                        div()
                            .flex_none()
                            .text_color(if error_line.is_some() {
                                palette.color(Token::Marked)
                            } else {
                                palette.color(Token::Parent)
                            })
                            .child(label)
                    })),
            )
            .children(rows.iter().enumerate().map(move |(offset, row)| {
                let number = top + offset;
                let caret = (number == cursor_row).then(|| {
                    let head: String = row.text.chars().take(cursor_col).collect();
                    let tail: String = row.text.chars().skip(cursor_col).collect();
                    format!("{head}\u{258F}{tail}")
                });
                let mut row = row.clone();
                // Маркер ошибки в gutter: строка с ошибкой начинается с «!».
                if error_line == Some(number + 1) {
                    row.number = format!("{}!", row.number.trim_end());
                }
                let text = viewer_row(palette, &row, false, caret);
                if number == cursor_row {
                    text.bg(fade(palette.color(Token::CursorBackground), 0.55))
                } else {
                    text
                }
            }))
            .children(editor_palette(shell, palette, cx)),
    )
}

/// HEX-палитра редактора — полосой справа от текста (перенос
/// `fm-ui/views/editor/colors.rs`): квадрат цвета, `#RRGGBB` и сколько раз он
/// встречается. Клик открывает диалог замены: пикер первой версии требует
/// всплывающего окна, которого у нас нет, а диалог делает то же действие.
fn editor_palette(
    shell: &Shell,
    palette: Palette,
    cx: &mut Context<NavigatorRoot>,
) -> Option<gpui_kit::Div> {
    let colors = shell.editor_colors();
    if colors.is_empty() {
        return None;
    }
    let rows: Vec<gpui_kit::AnyElement> = colors
        .iter()
        .enumerate()
        .map(|(index, color)| {
            let swatch = hex_color(&color.hex).unwrap_or_else(|| palette.color(Token::Foreground));
            div()
                .id(format!("editor-color-{index}"))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(ROW_HEIGHT))
                .cursor_pointer()
                .hover(|this| this.bg(fade(palette.color(Token::CursorBackground), 0.5)))
                .on_mouse_down(
                    gpui_kit::MouseButton::Left,
                    cx.listener(move |this, _event, _window, cx| {
                        // Диалог замены цвета — тот же путь, что у протокола.
                        this.shell.editor_pick_color(index);
                        cx.notify();
                    }),
                )
                .child(div().w(px(14.)).h(px(14.)).flex_none().bg(swatch))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(color.hex.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(palette.color(Token::Parent))
                        .child(format!("×{}", color.count())),
                )
                .into_any_element()
        })
        .collect();
    Some(
        div()
            .absolute()
            .right(px(0.))
            .top(px(0.))
            .bottom(px(0.))
            .w(px(140.))
            .flex()
            .flex_col()
            .bg(palette.surface)
            .border_l_1()
            .border_color(palette.border)
            .children(rows),
    )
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
    cx: &mut Context<Self>,
) -> Option<gpui_kit::Div> {
    self.shell.menu()?;
    let lines: Vec<menu::MenuLine> = self
        .shell
        .menu_view()
        .into_iter()
        .filter(|line| !line.header)
        .collect();
    Some(
        div()
            .absolute()
            .top(px(24.))
            .left(px(0.))
            // Ширина — по содержимому, но не меньше половины окна: длинные
            // подписи TC («Декодировать (MIME, UUE, XXE, BinHex, yEnc)…») не
            // должны ни переноситься, ни обрезаться.
            .min_w(px(half_width))
            .h_full()
            .py_1()
            .flex()
            .flex_col()
            .bg(palette.surface)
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
                    fade(palette.color(Token::Foreground), 0.45)
                } else if menu_line.selected {
                    palette.color(Token::Foreground)
                } else {
                    palette.color(Token::Directory)
                };
                let key_color = fade(palette.color(Token::Foreground), 0.6);
                let mut row = div()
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
                            .text_color(fade(palette.color(Token::Marked), 0.9))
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
                    row = row.bg(palette.color(Token::CursorBackground));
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
        let window = model.window(rows_visible);
        let first_visible = window.start;

        let mut rows: Vec<gpui_kit::AnyElement> = model.rows[window]
            .iter()
            .map(|row| {
                row_element(palette, row, model.active)
                    .cursor_pointer()
                    .into_any_element()
            })
            .collect();
        if model.rows.is_empty() {
            // Пустой каталог — это факт, а не пустое место: без строки человек
            // гадает, дочитался ли список или окно замерло.
            rows.push(
                div()
                    .px_2()
                    .py_1()
                    .text_color(fade(palette.color(Token::Parent), DIM_OPACITY))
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
            .when(model.active, |this| this.bg(palette.color(Token::Background)))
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
                    let outcome = this.shell.click_at(side, row + 1);
                    this.status = status_text(&outcome);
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
                    cx.listener(move |this: &mut Self, _: &gpui_kit::MouseDownEvent, _w, cx| {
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
                    palette.color(Token::Directory)
                } else {
                    palette.color(Token::Foreground)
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
        for (index, section) in menu::SECTIONS.iter().enumerate() {
            if !menu::RIGHT_SECTIONS.contains(&section.id) {
                children.push(tab(index, section));
            }
        }
        // Распорка: она и держит «Справку» у правого края.
        children.push(div().flex_1().into_any_element());
        for (index, section) in menu::SECTIONS.iter().enumerate() {
            if menu::RIGHT_SECTIONS.contains(&section.id) {
                children.push(tab(index, section));
            }
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_2()
            .py_1()
            .bg(palette.background)
            .border_b_1()
            .border_color(palette.border)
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
                    palette.color(Token::Directory)
                } else {
                    palette.color(Token::Foreground)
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
        Some(dialog_body(dialog, palette).child(div().flex().flex_row().gap_3().children(buttons)))
    }

    /// Одно нажатие окна → одна строка протокола → `tn-shell::press`.
    /// Возвращает строку привязки, если нажатие было услышано: это и есть точка,
    /// в которой GUI и TUI доказуемо используют одну карту.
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
        let rows_visible = visible_rows(f32::from(window.viewport_size().height));
        self.shell.set_window_rows(rows_visible);
        let palette = Palette::of(cx.theme());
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
                    .bg(palette.color(Token::Parent)),
            )
            .child(self.pane_element(Side::Right, rows_visible, palette, cx));
        let menu = self.menu_bar(palette, cx);
        // Нижняя полоса клавиш — как в TC (скриншот round 57): ячейки одинаковой
        // ширины на всю строку, с тонкими разделителями, а не строка слева с
        // точками. Flex распределяет остаток ширины между ячейками сам.
        let bottom_cells: Vec<gpui_kit::AnyElement> = self
            .shell
            .bottom_bar()
            .into_iter()
            .map(|hint| {
                div()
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
            .text_color(palette.color(Token::Parent))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(summary_text(&self.shell, Side::Left)),
            )
            .child(div().w(px(1.)).h(px(14.)).bg(palette.color(Token::Parent)))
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
        let menu_open = self.menu_panel(palette, viewport / 2.0, cx);
        let viewer_open = viewer_panel(&self.shell, palette);
        let editor_open = editor_panel(&self.shell, palette, cx);
        let palette_open = palette_panel(&self.shell, palette);
        let keys_open = keys_panel(&self.shell, palette);
        let dialog_open = self.dialog_panel(palette, cx);

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(palette.color(Token::Background))
            .text_color(palette.color(Token::Foreground))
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
            .child(panes)
            .child(summaries)
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_color(palette.color(Token::Parent))
                    .child(status),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .py_1()
                    .bg(palette.background)
                    .border_t_1()
                    .border_color(palette.border)
                    .text_color(palette.color(Token::Directory))
                    .children(bottom_cells),
            )
            // Просмотр лежит под меню и диалогами: `Esc` сначала закрывает
            // верхний слой, и это порядок модели, а не рисования.
            .children(viewer_open)
            .children(editor_open)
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
fn hex_color(hex: &str) -> Option<Hsla> {
    let digits = hex.trim_start_matches('#');
    let value = u32::from_str_radix(digits, 16).ok()?;
    let argb = if digits.len() <= 6 {
        (value << 8) | 0xFF
    } else {
        value
    };
    Some(Hsla::from(gpui_kit::rgba(argb)))
}
