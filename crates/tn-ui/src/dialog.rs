//! Единый слой модальных диалогов и кнопок из темы (`gpui-kit` + `gpui-kit-theme`).
//!
//! Правило проекта (`AGENTS.md` §5, `.agents/skills/ui/SKILL.md` §3, §5, §6, §8, `docs/UI.md` §4–§8):
//! никаких самодельных `div`-кнопок, символьных `[ ]`/`[x]`/`>` из текстового протокола и угловых
//! плашек `top(24)/left(24)`. Любой диалог главного окна, просмотра (`F3`) и правки (`F4`) рисуется
//! этим модулем: затемнение `theme.overlay`, поверхность `palette.panel` с `theme.radius_lg`,
//! шапка `DialogHeader` в цветах и на высоте семейной полосы заголовка (`title_bar_look`/`TITLE_BAR_HEIGHT`), контролы `Checkbox`, поля ввода с рамкой
//! `theme.input`/`palette.accent` и полоса `DialogFooter` с кнопками `Button` размера `CONTROL_SIZE`.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::dialog::{DialogFooter, DialogHeader};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, IconName, Selectable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Focusable as _, IntoElement, MouseButton, MouseDownEvent, SharedString, Window, div, px};
use gpui_kit_theme::roles::{hover_background, title_bar_look};
use gpui_kit_theme::{
    CONTROL_SIZE, Palette, RADIUS_CONTROL, RADIUS_SURFACE, ROW_HEIGHT, TEXT, TITLE_BAR_HEIGHT,
    TOOLBAR_CONTROL, TextToken as _,
};

use tn_core::dialog::{CheckValue, Choice, ConfirmAction, Dialog, DialogKind, RowValue};
use tn_shell::Shell;

use crate::gui::{SOFT_ACCENT_FILL, fade};

/// Одна ширина карточки диалога: содержимое не может её раздвинуть. Иначе появление
/// `изм.`, длинного имени или новой кнопки заставляло бы окно прыгать.
pub(crate) const DIALOG_WIDTH: f32 = 480.0;
/// Место под отметку `изм.` в строке свойств: занято всегда, поэтому дата и кнопка
/// «Текущие» не сдвигаются, когда правка появляется.
const MARKER_WIDTH: f32 = 32.0;
/// Предел высоты тела диалога: шапка и полоса кнопок всегда остаются в окне.
const DIALOG_BODY_MAX_HEIGHT: f32 = 420.0;
/// Высота однострочного поля ввода — в один шаг с компактными контролами темы.
const INPUT_HEIGHT: f32 = 24.0;
/// Плотность карточки: она дышит как панель, а не как страница (`family-ui` §4). Боковой отступ —
/// шаг шкалы 6, вертикальный — 4, между строками — 3: после FM-108 диалог уплотнён ещё одним
/// шагом, до ритма TC (FM-108, второй шаг). Числа живут здесь, а не в вёрстке: тело диалога, палитра,
/// экран клавиш и прогресс берут одни и те же значения, иначе плотность снова разъедется по экранам.
const DIALOG_PAD_X: f32 = 6.0;
const DIALOG_PAD_Y: f32 = 4.0;
const DIALOG_GAP: f32 = 3.0;
/// Отступ модального слоя от края окна: карточка не липнет к рамке, но и не поджимается до
/// «диалога на подложке».
const OVERLAY_PAD: f32 = 4.0;

/// Действие пользователя в диалоге, передаваемое владельцу модели (`tn-shell`).
#[derive(Clone, Debug)]
pub(crate) enum DialogInputTarget {
    Text,
    FormField(usize),
    DateRow { index: usize, id: String },
}

#[derive(Clone, Debug)]
pub(crate) enum DialogAction {
    InputChanged {
        target: DialogInputTarget,
        text: String,
        caret: usize,
        selection: Option<(usize, usize)>,
    },
    InputFocused(DialogInputTarget),
    Accept,
    Choose(Choice),
    Cancel,
    FocusField(usize),
    FocusRow(usize),
    ToggleRow(usize),
    DateNow(String),
    PickAccept(usize),
}

/// Фиксированная ширина всех штатных текстовых кнопок (шаг сетки 4: `32 × 4 = 128`).
/// Текст центрируется внутри кнопки, а если не влезает — обрезается многоточием внутри
/// `gpui-kit::Button` и никогда не расширяет кнопку.
pub(crate) const BUTTON_WIDTH: f32 = 112.0;

/// Штатная текстовая кнопка фиксированной ширины из `gpui-kit` и `gpui-kit-theme`:
/// все кнопки действий диалогов и панелей строго одной ширины (`BUTTON_WIDTH`), текст по центру,
/// переполнение режется внутри без расширения кнопки.
pub(crate) fn theme_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Button {
    Button::new(id.into())
        .with_size(CONTROL_SIZE)
        .w(px(BUTTON_WIDTH))
        .min_w(px(BUTTON_WIDTH))
        .max_w(px(BUTTON_WIDTH))
        .flex_none()
        .overflow_hidden()
        .justify_center()
        .label(label)
}

/// Штатная иконочная кнопка размера `TOOLBAR_CONTROL` из `gpui-kit` и `gpui-kit-theme`.
pub(crate) fn theme_icon_button(id: impl Into<SharedString>, icon: impl Into<Icon>) -> Button {
    Button::new(id.into())
        .with_size(CONTROL_SIZE)
        .w(TOOLBAR_CONTROL)
        .min_w(TOOLBAR_CONTROL)
        .max_w(TOOLBAR_CONTROL)
        .h(TOOLBAR_CONTROL)
        .flex_none()
        .overflow_hidden()
        .justify_center()
        .icon(icon.into())
}

/// Кнопка вкладки по содержимому: фиксированной ширины нет, подпись не сжимается и не режется.
pub(crate) fn theme_tab_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Button {
    Button::new(id.into())
        .with_size(CONTROL_SIZE)
        .flex_none()
        .label(label)
}

/// Кнопка-тумблер шапок/режимов (RO/RW, Перенос, UTF-8, LF, Читать, Бумага) по ширине подписи.
pub(crate) fn theme_toggle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Button {
    Button::new(id.into())
        .with_size(CONTROL_SIZE)
        .h(TOOLBAR_CONTROL)
        .flex_none()
        .label(label)
}

/// Обрезка длинного пути с начала (`…tail`), чтобы имя файла и конечный каталог всегда читались.
pub(crate) fn clip_path_start(path: &str, max_chars: usize) -> String {
    let count = path.chars().count();
    if count <= max_chars || max_chars <= 1 {
        return path.to_string();
    }
    let skip = count - (max_chars - 1);
    let tail: String = path.chars().skip(skip).collect();
    format!("…{tail}")
}

/// Тонкая прямоугольная каретка шириной 1.5 px вместо текстового символа `▏`.
fn accent_caret(palette: Palette) -> gpui_kit::Div {
    div().w(px(1.5)).h(TEXT).flex_none().bg(palette.accent)
}

/// Штатная flex-кнопка исключительно для нижней панели функциональных клавиш `F1..F10`:
/// тот же `gpui-kit::Button` с центрированным текстом и обрезкой, но с `.flex_1()`.
pub(crate) fn theme_flex_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> Button {
    Button::new(id.into())
        .with_size(CONTROL_SIZE)
        .ghost()
        .flex_1()
        .min_w(px(0.))
        .px_1()
        .overflow_hidden()
        .justify_center()
        .label(label)
}

/// Карточка диалога по центру окна. Подложка (`theme.overlay`, перехват указателя)
/// — только у модального: инструмент не закрывает панели ни от клавиш, ни от мыши,
/// клик мимо его карточки уходит панели под ним.
fn modal_shell(
    palette: Palette,
    overlay: gpui_kit::Hsla,
    radius_surface: gpui_kit::Pixels,
    modal: bool,
    fill: bool,
    header: DialogHeader,
    body: impl IntoElement,
    footer: Option<DialogFooter>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let mut card = div()
        .flex()
        .flex_col()
        .text_body()
        .overflow_hidden()
        .bg(palette.panel)
        // Клик внутри карточки не уходит в список панелей под диалогом.
        .occlude()
        .child(header)
        .child(body);
    if fill {
        // Окно инструмента: карточка — во всю площадь окна, рамку даёт само окно.
        // Было: фиксированная карточка по центру пустого окна — «диалог на
        // огромной подложке» (человек с живой машины).
        card = card.w_full().h_full();
    } else {
        card = card
            .w(px(DIALOG_WIDTH))
            // Сохраняем штатную ширину, но разрешаем карточке сжиматься внутри viewport
            // (padding overlay уже вычтен flex-контейнером).
            .min_w(px(0.))
            .max_w(px(DIALOG_WIDTH))
            .rounded(radius_surface)
            .border_1()
            .border_color(palette.border);
    }
    if let Some(footer) = footer {
        card = card.child(footer);
    }
    let mut shell_div = div()
        .id("modal-overlay")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center();
    if !fill {
        shell_div = shell_div.p(px(OVERLAY_PAD));
    }
    if modal {
        // Вся модальная подложка, а не только карточка, закрывает панели от указателя.
        shell_div = shell_div
            .bg(overlay)
            .occlude()
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            });
    }
    shell_div.child(card)
}

type CloseCallback<V> = Rc<dyn Fn(&mut V, &mut Context<V>)>;
type ActionCallback<V> = Rc<dyn Fn(&mut V, DialogAction, &mut Context<V>)>;

struct DialogInputState {
    input: Entity<InputState>,
    was_active: bool,
    syncing: Rc<std::cell::Cell<bool>>,
    _subscription: gpui_kit::Subscription,
}

/// Ключевое состояние настоящего однострочного поля GPUI Kit 0.12.0.
/// Рендер только читает/подключает сущность; текстовые события синхронизируются в модель оболочки.
fn dialog_input<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    key: String,
    value: String,
    caret: Option<usize>,
    selection: Option<(usize, usize)>,
    target: DialogInputTarget,
    focus_on_mount: bool,
    act: &ActionCallback<V>,
) -> Input {
    let weak_root = cx.weak_entity();
    let input_target = target.clone();
    let input_action = Rc::clone(act);
    let initial = value.clone();
    let state = window.use_keyed_state(
        SharedString::from(key),
        cx,
        move |window, cx| {
            let syncing = Rc::new(std::cell::Cell::new(false));
            let syncing_sub = Rc::clone(&syncing);
            let input = cx.new(|cx| InputState::new(window, cx).default_value(initial.clone()));
            let pos = caret.unwrap_or_else(|| initial.len());
            let start_end = selection.unwrap_or((pos, pos));
            syncing.set(true);
            input.update(cx, |state, cx| {
                state.set_selected_range(start_end.0.min(start_end.1)..start_end.0.max(start_end.1), cx);
                if focus_on_mount {
                    state.focus_handle(cx).focus(window, cx);
                }
            });
            syncing.set(false);
            let weak_root = weak_root.clone();
            let act = Rc::clone(&input_action);
            let subscription = cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
                if syncing_sub.get() {
                    return;
                }
                let action = match event {
                    InputEvent::Change => {
                        let state = input.read(cx);
                        let range = state.selected_range();
                        DialogAction::InputChanged {
                            target: input_target.clone(),
                            text: state.value().to_string(),
                            caret: state.cursor(),
                            selection: (range.start < range.end).then_some((range.start, range.end)),
                        }
                    }
                    InputEvent::Focus => DialogAction::InputFocused(input_target.clone()),
                    InputEvent::PressEnter { .. } => DialogAction::Accept,
                    InputEvent::Blur => return,
                };
                let _ = weak_root.update(cx, |this, cx| act(this, action, cx));
            });
            DialogInputState {
                input,
                was_active: focus_on_mount,
                syncing,
                _subscription: subscription,
            }
        },
    );

    state.update(cx, |holder, cx| {
        holder.syncing.set(true);
        if focus_on_mount && !holder.was_active {
            holder.input.read(cx).focus_handle(cx).focus(window, cx);
        }
        holder.was_active = focus_on_mount;
        let value_changed = holder.input.read(cx).value().as_ref() != value.as_str();
        let selection_changed = caret.map(|pos| {
            let range = selection.unwrap_or((pos, pos));
            let expected_start = range.0.min(range.1);
            let expected_end = range.0.max(range.1);
            let state = holder.input.read(cx);
            let current = state.selected_range();
            (
                expected_start,
                expected_end,
                current.start != expected_start || current.end != expected_end,
            )
        });
        if value_changed || selection_changed.is_some_and(|(_, _, changed)| changed) {
            let value = value.clone();
            holder.input.update(cx, |state, cx| {
                if value_changed {
                    state.set_value(value, window, cx);
                }
                if let Some((expected_start, expected_end, _)) = selection_changed {
                    state.set_selected_range(expected_start..expected_end, cx);
                }
            });
        }
        holder.syncing.set(false);
    });
    let input = state.read(cx).input.clone();
    Input::new(&input)
        .appearance(false)
        .bordered(false)
        .focus_bordered(false)
        .h(px(INPUT_HEIGHT))
        .w_full()
}

/// Шапка диалога — семейная полоса заголовка: цвета `title_bar_look` и высота
/// `TITLE_BAR_HEIGHT`, как у полосы главного окна; кнопка закрытия — штатная
/// иконочная, подсказка — из модели. В окне инструмента шапку не рисуем: там
/// заголовок — полоса окна (компонент темы в `ToolWindow`), а не карточки.
fn header_bar<V: 'static>(
    title: String,
    palette: Palette,
    window: &Window,
    on_close: Option<CloseCallback<V>>,
    cx: &mut Context<V>,
) -> DialogHeader {
    let look = title_bar_look(&palette, window.is_window_active());
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .h_full()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(look.foreground)
                .child(title),
        );
    if let Some(close) = on_close {
        row = row.child(
            theme_icon_button("dialog-close", IconName::Close)
                .ghost()
                // Подсказка — из модели, как у кнопок тулбара и шапок: название действия и
                // клавиша отмены. Литералов в окне нет.
                .tooltip(tn_core::menu::tooltip("Закрыть", Some(tn_core::menu::CLOSE_KEY)))
                .on_click(cx.listener(move |this, _, _window, cx| {
                    close(this, cx);
                })),
        );
    }
    DialogHeader::new()
        .h(TITLE_BAR_HEIGHT)
        .px(px(DIALOG_PAD_X))
        .bg(look.background)
        .border_b_1()
        .border_color(palette.border)
        .child(row)
}

/// Однострочное поле ввода в рамке темы (`theme.input` в покое, `palette.accent` в фокусе).
fn framed_input(
    palette: Palette,
    input_border: gpui_kit::Hsla,
    radius_control: gpui_kit::Pixels,
    text: impl IntoElement,
    focused: bool,
) -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .min_h(px(INPUT_HEIGHT))
        .px_2()
        .py_0p5()
        .rounded(radius_control)
        .bg(palette.content)
        .border_1()
        .border_color(if focused { palette.accent } else { input_border })
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(palette.text)
        .child(text)
}

/// Компактное однострочное поле ввода пути в шапке панели в стиле TC:
/// без скруглений и лишних отступов, ровно в высоту строки.
fn inline_framed_input(
    palette: Palette,
    text: impl IntoElement,
) -> gpui_kit::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .h(ROW_HEIGHT)
        .px_1()
        .bg(palette.content)
        .border_1()
        .border_color(palette.accent)
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(palette.text)
        .child(text)
}

/// Встроенное поле редактирования пути в шапке панели (использует тот же `dialog_input`).
pub(crate) fn inline_path_input<V: 'static>(
    dialog: &Dialog,
    dialog_gen: u64,
    palette: Palette,
    window: &mut Window,
    cx: &mut Context<V>,
    on_action: impl Fn(&mut V, DialogAction, &mut Context<V>) + 'static,
) -> gpui_kit::Div {
    let act: ActionCallback<V> = Rc::new(on_action);
    let control = dialog_input(
        window,
        cx,
        format!("inline-path-{dialog_gen}"),
        dialog.text.clone(),
        Some(dialog.caret()),
        dialog.selection(),
        DialogInputTarget::Text,
        true,
        &act,
    );
    inline_framed_input(palette, control)
}

/// Является ли кнопка разрушающим подтверждением (удаление мимо корзины, потеря буфера).
fn is_destructive_choice(kind: DialogKind, choice: Choice) -> bool {
    matches!(
        (kind, choice),
        (DialogKind::Confirm(ConfirmAction::PermanentDelete), Choice::Yes)
            | (DialogKind::Confirm(ConfirmAction::EditorReload), Choice::Reload)
            | (DialogKind::Confirm(ConfirmAction::EditorOverwrite), Choice::Yes)
            | (_, Choice::Discard)
    )
}

/// Является ли кнопка главным действием диалога (`UI.md` §4).
fn is_primary_choice(kind: DialogKind, choice: Choice) -> bool {
    choice == Choice::Apply
        || choice.is_default()
        || (kind == DialogKind::Conflict && choice == Choice::Overwrite)
}

/// Модальный диалог модели (`Dialog`) — общий для главного окна и окон `F3`/`F4`.
pub(crate) fn dialog_layer<V: 'static>(
    dialog: &Dialog,
    dialog_gen: u64,
    palette: Palette,
    window: &mut Window,
    cx: &mut Context<V>,
    fill: bool,
    on_action: impl Fn(&mut V, DialogAction, &mut Context<V>) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let theme = cx.theme();
    let overlay = theme.overlay;
    let input_border = theme.input;
    let radius_control = px(RADIUS_CONTROL);
    let radius_surface = px(RADIUS_SURFACE);

    let act: ActionCallback<V> = Rc::new(on_action);
    let close_act = Rc::clone(&act);
    let header = if fill {
        // В окне инструмента заголовок — полоса окна (компонент темы в `ToolWindow`):
        // карточке своя шапка не нужна, двойной заголовок хуже одного.
        DialogHeader::new()
    } else {
        header_bar(
            dialog.title.clone(),
            palette,
            window,
            Some(Rc::new(move |this, cx| {
                close_act(this, DialogAction::Cancel, cx);
            })),
            cx,
        )
    };

    let mut body = div()
        .overflow_y_scrollbar()
        .px(px(DIALOG_PAD_X))
        .py(px(DIALOG_PAD_Y))
        .flex()
        .flex_col()
        .gap(px(DIALOG_GAP));
    if fill {
        // В окне инструмента высота — окно: тело тянется и скроллится внутри него,
        // а не упирается в потолочный максимум карточки слоя.
        body = body.flex_1().min_h(px(0.));
    } else {
        body = body.max_h(px(DIALOG_BODY_MAX_HEIGHT));
    }

    let has_controls = dialog.is_form()
        || dialog.has_input()
        || dialog.has_rows()
        || matches!(
            dialog.kind,
            DialogKind::Pick | DialogKind::Outline | DialogKind::CompareTransfer
        );
    let preview_below = matches!(dialog.kind, DialogKind::MassRename);
    if !preview_below {
        for text in dialog.prompt.split('\n').filter(|line| !line.is_empty()) {
            body = body.child(
                div()
                    .text_color(if has_controls {
                        palette.text_muted
                    } else {
                        palette.text
                    })
                    .child(text.to_string()),
            );
        }
    }

    if dialog.is_form() {
        let fields = dialog.fields();
        for (index, (label, value)) in dialog.field_labels().iter().zip(fields.iter()).enumerate() {
            let active = index == dialog.active_field();
            let focus_act = Rc::clone(&act);
            let selection = active.then(|| dialog.selection()).flatten();
            let caret = if active { Some(dialog.caret()) } else { None };
            let control = dialog_input(
                window,
                cx,
                format!("dialog-form-field-{index}-{dialog_gen}"),
                value.clone(),
                caret,
                selection,
                DialogInputTarget::FormField(index),
                active,
                &act,
            );
            body = body.child(
                div()
                    .id(SharedString::from(format!("dialog-field-{index}")))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .w_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                            focus_act(this, DialogAction::FocusField(index), cx);
                        }),
                    )
                    .child(div().text_color(palette.text_muted).child((*label).to_string()))
                    .child(framed_input(
                        palette,
                        input_border,
                        radius_control,
                        control,
                        active,
                    )),
            );
        }
        if preview_below && !dialog.prompt.is_empty() {
            let mut preview = div()
                .flex()
                .flex_col()
                .gap_0p5()
                .w_full()
                .p_2()
                .rounded(radius_control)
                .bg(palette.content)
                .border_1()
                .border_color(palette.border);
            for line in dialog.prompt.split('\n').filter(|line| !line.is_empty()) {
                let conflict = line.contains("конфликт") || line.contains("ошибка");
                preview = preview.child(
                    div()
                        .text_color(if conflict {
                            palette.danger
                        } else {
                            palette.text_muted
                        })
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(line.to_string()),
                );
            }
            body = body.child(preview);
        }
    } else if dialog.has_input() {
        let control = dialog_input(
            window,
            cx,
            format!(
                "dialog-text-{}-{}-{dialog_gen}",
                dialog.title,
                dialog.context.as_deref().unwrap_or("")
            ),
            dialog.text.clone(),
            Some(dialog.caret()),
            dialog.selection(),
            DialogInputTarget::Text,
            true,
            &act,
        );
        body = body.child(framed_input(
            palette,
            input_border,
            radius_control,
            control,
            true,
        ));
        if matches!(dialog.kind, DialogKind::Transfer { .. }) {
            let toggle_act = Rc::clone(&act);
            let hover = hover_background(&palette);
            body = body.child(
                div()
                    .id("transfer-policy-row")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .min_h(ROW_HEIGHT)
                    .px_2()
                    .rounded(radius_control)
                    .border_1()
                    .border_color(palette.border)
                    .hover(move |this| this.bg(hover))
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        toggle_act(this, DialogAction::ToggleRow(0), cx);
                    }))
                    .child(
                        div()
                            .text_color(palette.text_muted)
                            .child("При совпадении имён:"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .text_color(palette.text)
                            .child(dialog.transfer_policy_label())
                            .child(
                                Icon::new(gpui_kit::assets::IconName::ChevronsUpDown)
                                    .size(TEXT)
                                    .text_color(palette.text_muted),
                            ),
                    ),
            );
            let verify_act = Rc::clone(&act);
            let verify_hover = hover_background(&palette);
            body = body.child(
                div()
                    .id("transfer-verify-row")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .min_h(ROW_HEIGHT)
                    .px_2()
                    .rounded(radius_control)
                    .border_1()
                    .border_color(palette.border)
                    .hover(move |this| this.bg(verify_hover))
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        verify_act(this, DialogAction::ToggleRow(1), cx);
                    }))
                    .child(
                        div()
                            .text_color(palette.text_muted)
                            .child("Проверка копии:"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .text_color(palette.text)
                            .child(dialog.transfer_verify_label())
                            .child(
                                Icon::new(gpui_kit::assets::IconName::ChevronsUpDown)
                                    .size(TEXT)
                                    .text_color(palette.text_muted),
                            ),
                    ),
            );
            if matches!(dialog.kind, DialogKind::Transfer { moving: false }) {
                let compare_act = Rc::clone(&act);
                let compare_hover = hover_background(&palette);
                body = body.child(
                    div()
                        .id("transfer-compare-row")
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .min_h(ROW_HEIGHT)
                        .px_2()
                        .rounded(radius_control)
                        .border_1()
                        .border_color(palette.border)
                        .hover(move |this| this.bg(compare_hover))
                        .on_click(cx.listener(move |this, _, _w, cx| {
                            compare_act(this, DialogAction::ToggleRow(2), cx);
                        }))
                        .child(
                            div()
                                .text_color(palette.text_muted)
                                .child("Сравнение:"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1p5()
                                .text_color(palette.text)
                                .child(dialog.transfer_compare_mode_label())
                                .child(
                                    Icon::new(gpui_kit::assets::IconName::ChevronsUpDown)
                                        .size(TEXT)
                                        .text_color(palette.text_muted),
                                ),
                        ),
                );
            }
        }
        if matches!(dialog.kind, DialogKind::Split) {
            let split_act = Rc::clone(&act);
            let split_hover = hover_background(&palette);
            body = body.child(
                div()
                    .id("split-source-row")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .min_h(ROW_HEIGHT)
                    .px_2()
                    .rounded(radius_control)
                    .border_1()
                    .border_color(palette.border)
                    .hover(move |this| this.bg(split_hover))
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        split_act(this, DialogAction::ToggleRow(0), cx);
                    }))
                    .child(
                        div()
                            .text_color(palette.text_muted)
                            .child("Исходник после разрезания:"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .text_color(palette.text)
                            .child(dialog.split_delete_source_label())
                            .child(
                                Icon::new(gpui_kit::assets::IconName::ChevronsUpDown)
                                    .size(TEXT)
                                    .text_color(palette.text_muted),
                            ),
                    ),
            );
        }
    }

    if matches!(dialog.kind, DialogKind::Pick | DialogKind::Outline)
        && !dialog.pick_items().is_empty()
    {
        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(radius_control)
            .bg(palette.content)
            .border_1()
            .border_color(input_border)
            .overflow_hidden();
        for (index, item) in dialog.pick_items().iter().enumerate() {
            let current = index == dialog.pick_index();
            let pick_act = Rc::clone(&act);
            list = list.child(
                div()
                    .id(SharedString::from(format!("dialog-pick-{index}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .min_h(ROW_HEIGHT)
                    .px_2()
                    .gap_2()
                    .text_color(if current { palette.accent } else { palette.text })
                    .when(current, |this| {
                        this.bg(fade(palette.accent, SOFT_ACCENT_FILL))
                    })
                    .hover(move |this| this.bg(palette.row_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                            pick_act(this, DialogAction::PickAccept(index), cx);
                        }),
                    )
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
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(item.clone()),
                    ),
            );
        }
        body = body.child(list);
    }

    if matches!(dialog.kind, DialogKind::CompareTransfer) {
        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(radius_control)
            .bg(palette.content)
            .border_1()
            .border_color(input_border)
            .overflow_hidden();
        for (index, line) in dialog.compare_lines().iter().enumerate() {
            let current = index == dialog.row_cursor();
            let toggle_act = Rc::clone(&act);
            let focus_act = Rc::clone(&act);
            let mut row = div()
                .id(SharedString::from(format!("dialog-compare-{index}")))
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .min_h(ROW_HEIGHT)
                .px_2()
                .gap_2()
                .text_color(if !line.selectable {
                    palette.text_muted
                } else if current {
                    palette.accent
                } else {
                    palette.text
                })
                .when(current, |this| {
                    this.bg(fade(palette.accent, SOFT_ACCENT_FILL))
                })
                .hover(move |this| this.bg(palette.row_hover));
            if line.selectable {
                row = row.child(
                    Checkbox::new(SharedString::from(format!("compare-check-{index}")))
                        .checked(line.checked)
                        .on_change(cx.listener(move |this, _checked, _window, cx| {
                            toggle_act(this, DialogAction::ToggleRow(index), cx);
                        })),
                );
            }
            row = row.child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                            focus_act(this, DialogAction::FocusRow(index), cx);
                        }),
                    )
                    .child(line.text.clone()),
            );
            list = list.child(row);
        }
        body = body.child(list);
    }

    if dialog.has_rows() {
        let mut group = None;
        for (index, row) in dialog.rows().iter().enumerate() {
            if group != Some(row.group) {
                let first = group.is_none();
                group = Some(row.group);
                body = body.child(
                    div()
                        .flex()
                        .flex_row()
                        .w_full()
                        .items_center()
                        .when(!first, |this| {
                            this.mt_1().pt_1p5().border_t_1().border_color(palette.border)
                        })
                        .child(
                            div()
                                .text_color(palette.text_muted)
                                .child(row.group.title().to_string()),
                        ),
                );
            }
            let cursor = index == dialog.row_cursor();
            let touched = row.touched();
            let row_box = div()
                .flex()
                .flex_row()
                .w_full()
                .min_h(ROW_HEIGHT)
                .items_center()
                .justify_between()
                .px_1p5()
                .py_0p5()
                .gap_3()
                .rounded(radius_control)
                .when(cursor, |this| {
                    this.bg(fade(palette.accent, SOFT_ACCENT_FILL))
                });

            let rendered = match &row.value {
                RowValue::Check { value, .. } => {
                    let toggle_act = Rc::clone(&act);
                    let checkbox = Checkbox::new(SharedString::from(format!("prop-check-{}", row.id)))
                        .checked(*value == CheckValue::On)
                        .indeterminate(*value == CheckValue::Mixed)
                        .label(row.label_with_letter())
                        .on_change(cx.listener(move |this, _checked, _window, cx| {
                            toggle_act(this, DialogAction::ToggleRow(index), cx);
                        }));
                    row_box.child(checkbox).child(
                        div()
                            .flex_none()
                            .w(px(MARKER_WIDTH))
                            .text_color(palette.accent)
                            .child(if touched { "изм." } else { "" }),
                    )
                }
                RowValue::Date { text, .. } => {
                    let focus_act = Rc::clone(&act);
                    let now_act = Rc::clone(&act);
                    let row_id = row.id.clone();
                    let control = dialog_input(
                        window,
                        cx,
                        format!("dialog-property-date-{}-{dialog_gen}", row.id),
                        text.clone(),
                        None,
                        None,
                        DialogInputTarget::DateRow { index, id: row.id.clone() },
                        cursor,
                        &act,
                    );
                    let date_input = div()
                        .id(SharedString::from(format!("prop-date-{}", row.id)))
                        .min_w(px(148.))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                                focus_act(this, DialogAction::FocusRow(index), cx);
                            }),
                        )
                        .child(framed_input(
                            palette,
                            input_border,
                            radius_control,
                            control,
                            cursor,
                        ));
                    let now_btn = theme_button(format!("prop-now-{}", row.id), "Текущие")
                        .outline()
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            now_act(this, DialogAction::DateNow(row_id.clone()), cx);
                        }));
                    row_box
                        .child(
                            div()
                                .flex_none()
                                .text_color(if cursor { palette.text } else { palette.text_muted })
                                .child(row.label.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(MARKER_WIDTH))
                                        .text_color(palette.accent)
                                        .child(if touched { "изм." } else { "" }),
                                )
                                .child(date_input)
                                .child(now_btn),
                        )
                }
                RowValue::Text(value) => {
                    let display = if value.is_empty() {
                        "—".to_string()
                    } else if row.id == "path" || row.id == "target" {
                        clip_path_start(value, 44)
                    } else {
                        value.clone()
                    };
                    row_box
                        .child(
                            div()
                                .flex_none()
                                .text_color(palette.text_muted)
                                .child(row.label.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .justify_end()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_color(palette.text)
                                .child(display),
                        )
                }
            };
            body = body.child(rendered);
        }
    }

    let selected = dialog.selected_choice();
    let buttons: Vec<gpui_kit::AnyElement> = dialog
        .choices
        .iter()
        .copied()
        .map(|choice| {
            let disabled = (choice == Choice::Apply && !dialog.dirty())
                || (dialog.has_input() && choice.is_default() && dialog.text.trim().is_empty());
            let active = selected == Some(choice);
            let destructive = is_destructive_choice(dialog.kind, choice);
            let primary = !disabled && active && is_primary_choice(dialog.kind, choice);
            let mut button = theme_button(
                format!("dialog-choice-{}", choice.id()),
                choice.title(),
            )
            .disabled(disabled);
            if disabled {
                button = button.outline();
            } else if destructive {
                button = if primary {
                    button.danger()
                } else {
                    button.danger().outline()
                };
            } else if primary {
                button = button.primary();
            } else {
                button = button.outline();
                if active {
                    button = button.selected(true);
                }
            }
            if !disabled {
                let choose_act = Rc::clone(&act);
                button = button.on_click(cx.listener(move |this, _, _window, cx| {
                    choose_act(this, DialogAction::Choose(choice), cx);
                }));
            }
            button.into_any_element()
        })
        .collect();

    let footer = DialogFooter::new()
        .px(px(DIALOG_PAD_X))
        .py_1()
        .bg(palette.chrome)
        .border_t_1()
        .border_color(palette.border)
        .flex_wrap()
        .justify_end()
        .gap_2()
        .children(buttons);

    modal_shell(palette, overlay, radius_surface, dialog.is_modal(), fill, header, body, Some(footer))
}

/// Модальная палитра команд (`Ctrl+Shift+P`) — та же поверхность и `overlay`, без угловых `px(24)`.
pub(crate) fn palette_layer<V: 'static>(
    shell: &Shell,
    palette: Palette,
    window: &Window,
    cx: &mut Context<V>,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
    on_pick: impl Fn(&mut V, tn_core::command::Command, &mut Context<V>) + 'static,
) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
    let state = shell.palette()?;
    let theme = cx.theme();
    let overlay = theme.overlay;
    let input_border = theme.input;
    let radius_control = px(RADIUS_CONTROL);
    let radius_surface = px(RADIUS_SURFACE);

    let header = header_bar("Палитра команд".to_string(), palette, window, Some(Rc::new(on_close)), cx);
    let mut body = div()
        .max_h(px(DIALOG_BODY_MAX_HEIGHT))
        .overflow_y_scrollbar()
        .px(px(DIALOG_PAD_X))
        .py(px(DIALOG_PAD_Y))
        .flex()
        .flex_col()
        .gap(px(DIALOG_GAP))
        .child(framed_input(
            palette,
            input_border,
            radius_control,
            div()
                .flex()
                .flex_row()
                .items_center()
                .child(state.query.clone())
                .child(accent_caret(palette)),
            true,
        ));

    let on_pick = Rc::new(on_pick);
    let matches = shell.palette_matches();
    let mut list = div()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_1()
        .rounded(radius_control)
        .bg(palette.content)
        .border_1()
        .border_color(palette.border)
        .overflow_y_scrollbar();
    for (index, item) in matches.iter().take(12).enumerate() {
        let active = index == 0;
        let command = item.command;
        let pick = Rc::clone(&on_pick);
        let hover = hover_background(&palette);
        let mut row = div()
            .id(format!("palette-row-{index}"))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .min_h(ROW_HEIGHT)
            .px_2()
            .rounded(radius_control)
            .when(active, |this| {
                this.bg(fade(palette.accent, SOFT_ACCENT_FILL))
            })
            .when(!active, |this| this.hover(move |this| this.bg(hover)))
            .text_color(if active { palette.text } else { palette.text_muted })
            .on_click(
                cx.listener(move |this: &mut V, _, _w, cx| {
                    pick(this, command, cx);
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(format!("{}. {}", index + 1, item.title)),
            );
        if let Some(key) = &item.key {
            row = row.child(div().flex_none().text_color(palette.text_muted).child(key.clone()));
        }
        list = list.child(row);
    }
    body = body.child(list);
    Some(modal_shell(
        palette,
        overlay,
        radius_surface,
        true,
        false,
        header,
        body,
        None,
    ))
}

/// Модальный экран привязок клавиш — та же поверхность и `overlay`.
pub(crate) fn keys_layer<V: 'static>(
    shell: &Shell,
    palette: Palette,
    window: &Window,
    cx: &mut Context<V>,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
    on_select: impl Fn(&mut V, isize, &mut Context<V>) + 'static,
) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
    let state = shell.keys_screen()?;
    let theme = cx.theme();
    let overlay = theme.overlay;
    let input_border = theme.input;
    let radius_control = px(RADIUS_CONTROL);
    let radius_surface = px(RADIUS_SURFACE);

    let header = header_bar("Горячие клавиши".to_string(), palette, window, Some(Rc::new(on_close)), cx);
    let prompt_muted = state.capturing;
    let prompt_el = if state.capturing {
        div()
            .text_color(palette.text_muted)
            .child("нажмите новую клавишу (Esc — отмена)")
    } else {
        div()
            .flex()
            .flex_row()
            .items_center()
            .child(state.query.clone())
            .child(accent_caret(palette))
    };
    let mut body = div()
        .max_h(px(DIALOG_BODY_MAX_HEIGHT))
        .overflow_y_scrollbar()
        .px(px(DIALOG_PAD_X))
        .py(px(DIALOG_PAD_Y))
        .flex()
        .flex_col()
        .gap(px(DIALOG_GAP))
        .child(
            framed_input(
                palette,
                input_border,
                radius_control,
                prompt_el,
                true,
            )
            .when(prompt_muted, |this| this.text_color(palette.text_muted)),
        );

    let on_select = Rc::new(on_select);
    let rows = shell.keys_rows();
    let mut list = div()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_1()
        .rounded(radius_control)
        .bg(palette.content)
        .border_1()
        .border_color(palette.border)
        .overflow_y_scrollbar();
    // Сохраняем строки перед выбранной, вместо того чтобы обрезать список на курсоре.
    let start = state.selected.saturating_sub(6).min(rows.len().saturating_sub(12));
    for (index, row) in rows.iter().skip(start).take(12).enumerate() {
        let row_index = start + index;
        let active = row_index == state.selected;
        let delta = row_index as isize - state.selected as isize;
        let select = Rc::clone(&on_select);
        let hover = hover_background(&palette);
        let chord = row
            .chord
            .map(|value| value.label())
            .unwrap_or_else(|| "—".to_string());
        list = list.child(
            div()
                .id(format!("keys-row-{row_index}"))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .min_h(ROW_HEIGHT)
                .px_2()
                .rounded(radius_control)
                .when(active, |this| {
                    this.bg(fade(palette.accent, SOFT_ACCENT_FILL))
                })
                .when(!active, |this| this.hover(move |this| this.bg(hover)))
                .on_click(
                    cx.listener(move |this: &mut V, _, _w, cx| {
                        select(this, delta, cx);
                    }),
                )
                .child(
                    div()
                        .text_color(if active { palette.text } else { palette.text_muted })
                        .child(row.title),
                )
                .child(
                    div()
                        .text_color(if row.is_default {
                            palette.text_muted
                        } else {
                            palette.accent
                        })
                        .child(if row.is_default {
                            chord
                        } else {
                            format!("{chord}  изм.")
                        }),
                ),
        );
    }
    body = body.child(list);
    if let Some(message) = &state.message {
        body = body.child(div().text_color(palette.text_muted).child(message.clone()));
    }
    Some(modal_shell(
        palette,
        overlay,
        radius_surface,
        true,
        false,
        header,
        body,
        None,
    ))
}

fn progress_bar_track(
    palette: Palette,
    radius_control: gpui_kit::Pixels,
    done: u64,
    total: u64,
) -> gpui_kit::Div {
    let fraction = if total > 0 {
        (done as f64 / total as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let width_pct = (fraction * 100.0).round() as u8;
    div()
        .w_full()
        .h(px(8.))
        .rounded(radius_control)
        .bg(palette.chrome)
        .border_1()
        .border_color(palette.border)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui_kit::relative(fraction))
                .bg(palette.accent)
                .id(format!("progress-{width_pct}")),
        )
}

/// Модальное окно хода операции: текущий файл, две полосы и кнопка «Остановить».
pub(crate) fn progress_layer<V: 'static>(
    job: &tn_shell::Current,
    palette: Palette,
    window: &Window,
    cx: &mut Context<V>,
    on_stop: impl Fn(&mut V, u64, &mut Context<V>) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let theme = cx.theme();
    let overlay = theme.overlay;
    let radius_control = px(RADIUS_CONTROL);
    let radius_surface = px(RADIUS_SURFACE);

    let title = match job.kind {
        "copy" => "Копирование",
        "move" => "Перемещение",
        "delete" => {
            if job.trash {
                "Удаление в корзину"
            } else {
                "Удаление навсегда"
            }
        }
        "split" => "Разрезать файл",
        "join" => "Собрать файлы",
        "search" => "Поиск",
        "size" => "Размер каталога",
        "dupes" => "Поиск дубликатов",
        "checksums" => "Контрольные суммы",
        "compare" => "Сравнение по содержанию",
        "compare-dirs" => "Сравнение каталогов",
        "verify" => "Проверка копии",
        "trash-restore" => "Возврат из корзины",
        "snapshot-take" => "Снимок каталога",
        "snapshot-compare" => "Сравнение снимков",
        "editor-open" => "Открыть в правке",
        "copy-paste" => "Вставить из буфера",
        "cut-paste" => "Переместить из буфера",
        "branch-selected" => "Ветка по отмеченным",
        "load-selection" => "Загрузить отметки",
        "columns-save" | "save-selection" => "Записать список",
        _ => "Операция",
    };
    let header = header_bar(title.to_string(), palette, window, None, cx);

    let file_name = job.current_file.as_deref().unwrap_or("подсчёт…").to_string();
    let file_pct = crate::gui::percent_of(job.file_done, job.file_total).unwrap_or(0);
    // Байты — мера только пока движок их считает: удаление и обратные операции
    // байты не двигают, и процент по байтам навсегда остался бы нулём.
    let total_pct = if job.bytes_done > 0 {
        crate::gui::percent_of(job.bytes_done, job.bytes_total).unwrap_or(0)
    } else {
        crate::gui::percent_of(job.files_done as u64, job.files_total as u64).unwrap_or(0)
    };
    let (overall_done, overall_total) = if job.bytes_total > 0 && job.bytes_done > 0 {
        (job.bytes_done, job.bytes_total)
    } else {
        (job.files_done as u64, job.files_total as u64)
    };

    let body = div()
        .px(px(DIALOG_PAD_X))
        .py(px(DIALOG_PAD_Y))
        .flex()
        .flex_col()
        .gap(px(DIALOG_GAP))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(palette.text_muted)
                .child(job.detail.clone()),
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(palette.text)
                .child(file_name),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .text_color(palette.text_muted)
                        .child("Текущий файл")
                        .child(format!("{file_pct}%")),
                )
                .child(progress_bar_track(
                    palette,
                    radius_control,
                    job.file_done,
                    job.file_total,
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .text_color(palette.text_muted)
                        .child(format!("Всего: {}/{}", job.files_done, job.files_total))
                        .child(format!("{total_pct}%")),
                )
                .child(progress_bar_track(
                    palette,
                    radius_control,
                    overall_done,
                    overall_total,
                )),
        );

    let job_id = job.id;
    let footer = DialogFooter::new()
        .px(px(DIALOG_PAD_X))
        .py_1()
        .bg(palette.chrome)
        .border_t_1()
        .border_color(palette.border)
        .justify_end()
        .child(
            theme_button("job-stop", "Остановить")
                .danger()
                .outline()
                .on_click(cx.listener(move |this, _, _w, cx| {
                    on_stop(this, job_id, cx);
                })),
        );

    modal_shell(
        palette,
        overlay,
        radius_surface,
        true,
        false,
        header,
        body,
        Some(footer),
    )
}

