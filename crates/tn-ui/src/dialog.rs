//! Единый слой модальных диалогов и кнопок из темы (`gpui-kit` + `gpui-kit-theme`).
//!
//! Правило проекта (`AGENTS.md` §5, `.agents/skills/ui/SKILL.md` §3, §5, §6, §8, `docs/UI.md` §4–§8):
//! никаких самодельных `div`-кнопок, символьных `[ ]`/`[x]`/`>` из текстового протокола и угловых
//! плашек `top(24)/left(24)`. Любой диалог главного окна, просмотра (`F3`) и правки (`F4`) рисуется
//! этим модулем: затемнение `theme.overlay`, поверхность `palette.panel` с `theme.radius_lg`,
//! шапка `DialogHeader` на ступени `palette.chrome`, контролы `Checkbox`, поля ввода с рамкой
//! `theme.input`/`palette.accent` и полоса `DialogFooter` с кнопками `Button` размера `CONTROL_SIZE`.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogFooter, DialogHeader};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, IconName, Selectable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{Context, IntoElement, MouseButton, MouseDownEvent, SharedString, div, px};
use gpui_kit_theme::{CONTROL_SIZE, Palette};

use tn_core::dialog::{CheckValue, Choice, ConfirmAction, Dialog, DialogKind, RowValue};
use tn_shell::Shell;

use crate::gui::{ROW_HEIGHT, SOFT_ACCENT_FILL, fade};

/// Одна ширина карточки диалога: содержимое не может её раздвинуть. Иначе появление
/// `изм.`, длинного имени или новой кнопки заставляло бы окно прыгать.
pub(crate) const DIALOG_WIDTH: f32 = 560.0;
/// Место под отметку `изм.` в строке свойств: занято всегда, поэтому дата и кнопка
/// «Текущие» не сдвигаются, когда правка появляется.
const MARKER_WIDTH: f32 = 32.0;
/// Предел высоты тела диалога: шапка и полоса кнопок всегда остаются в окне.
const DIALOG_BODY_MAX_HEIGHT: f32 = 460.0;
/// Высота однострочного поля ввода — в один шаг с компактными контролами темы.
const INPUT_HEIGHT: f32 = 26.0;

/// Действие пользователя в диалоге, передаваемое владельцу модели (`tn-shell`).
#[derive(Clone, Debug)]
pub(crate) enum DialogAction {
    Choose(Choice),
    Cancel,
    FocusField(usize),
    FocusRow(usize),
    ToggleRow(usize),
    DateNow(String),
    PickAccept(usize),
}

/// Фиксированная ширина всех штатных текстовых кнопок (шаг сетки 4: `26 × 4 = 104`).
/// Текст центрируется внутри кнопки, а если не влезает — обрезается многоточием внутри
/// `gpui-kit::Button` и никогда не расширяет кнопку.
pub(crate) const BUTTON_WIDTH: f32 = 104.0;

/// Фиксированный размер квадратной иконочной кнопки — **квадрат 32 px** на всё приложение
/// (шаг сетки 4: `8 × 4 = 32`; `FM-42`). Один размер у тулбара, шапок окон `F3`/`F4` и у закрытия
/// диалога: кнопки одного вида не должны отличаться между окнами.
pub(crate) const ICON_BUTTON_SIZE: f32 = 32.0;

/// Штатная текстовая кнопка фиксированной ширины из `gpui-kit` и `gpui-kit-theme`:
/// все кнопки диалогов и панелей строго одной ширины (`BUTTON_WIDTH`), текст по центру,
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

/// Штатная иконочная кнопка фиксированной ширины из `gpui-kit` и `gpui-kit-theme`.
pub(crate) fn theme_icon_button(id: impl Into<SharedString>, icon: IconName) -> Button {
    Button::new(id.into())
        .with_size(CONTROL_SIZE)
        .w(px(ICON_BUTTON_SIZE))
        .min_w(px(ICON_BUTTON_SIZE))
        .max_w(px(ICON_BUTTON_SIZE))
        .h(px(ICON_BUTTON_SIZE))
        .flex_none()
        .overflow_hidden()
        .justify_center()
        .icon(icon)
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
        .overflow_hidden()
        .justify_center()
        .label(label)
}

/// Модальная подложка во всё окно (`theme.overlay`) с центрированной карточкой диалога.
fn modal_shell(
    palette: Palette,
    overlay: gpui_kit::Hsla,
    radius_surface: gpui_kit::Pixels,
    header: DialogHeader,
    body: impl IntoElement,
    footer: Option<DialogFooter>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let mut card = div()
        .w(px(DIALOG_WIDTH))
        .min_w(px(DIALOG_WIDTH))
        .max_w(px(DIALOG_WIDTH))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(radius_surface)
        .bg(palette.panel)
        .border_1()
        .border_color(palette.border)
        // Клик внутри карточки не уходит в список панелей под диалогом.
        .occlude()
        .child(header)
        .child(body);
    if let Some(footer) = footer {
        card = card.child(footer);
    }
    div()
        .id("modal-overlay")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .bg(overlay)
        // Вся модальная подложка, а не только карточка, закрывает панели от указателя.
        .occlude()
        .on_scroll(|_, _, cx| {
            cx.stop_propagation();
        })
        .child(card)
}

type CloseCallback<V> = Rc<dyn Fn(&mut V, &mut Context<V>)>;
type ActionCallback<V> = Rc<dyn Fn(&mut V, DialogAction, &mut Context<V>)>;

/// Шапка модального окна: ступень `palette.chrome`, заголовок и штатная кнопка закрытия.
fn header_bar<V: 'static>(
    title: String,
    palette: Palette,
    on_close: Option<CloseCallback<V>>,
    cx: &mut Context<V>,
) -> DialogHeader {
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(palette.text)
                .child(title),
        );
    if let Some(close) = on_close {
        row = row.child(
            theme_icon_button("dialog-close", IconName::Close)
                .ghost()
                // Подсказка — из модели, как у кнопок тулбара и шапок: название действия и
                // клавиша отмены. Литералов в окне нет (`FM-42`).
                .tooltip(tn_core::menu::tooltip("Закрыть", Some(tn_core::menu::CLOSE_KEY)))
                .on_click(cx.listener(move |this, _, _window, cx| {
                    close(this, cx);
                })),
        );
    }
    DialogHeader::new()
        .px_3()
        .py_1p5()
        .bg(palette.chrome)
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
    palette: Palette,
    cx: &mut Context<V>,
    on_action: impl Fn(&mut V, DialogAction, &mut Context<V>) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let theme = cx.theme();
    let overlay = theme.overlay;
    let input_border = theme.input;
    let radius_control = theme.radius;
    let radius_surface = theme.radius_lg;

    let act: ActionCallback<V> = Rc::new(on_action);
    let close_act = Rc::clone(&act);
    let header = header_bar(
        dialog.title.clone(),
        palette,
        Some(Rc::new(move |this, cx| {
            close_act(this, DialogAction::Cancel, cx);
        })),
        cx,
    );

    let mut body = div()
        .max_h(px(DIALOG_BODY_MAX_HEIGHT))
        .overflow_y_scrollbar()
        .px_3()
        .py_2p5()
        .flex()
        .flex_col()
        .gap_2();

    let has_controls = dialog.is_form()
        || dialog.has_input()
        || dialog.has_rows()
        || matches!(dialog.kind, DialogKind::Pick | DialogKind::Outline);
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

    if dialog.is_form() {
        let fields = dialog.fields();
        for (index, (label, value)) in dialog.field_labels().iter().zip(fields.iter()).enumerate() {
            let active = index == dialog.active_field();
            let shown = if active {
                format!("{value}▏")
            } else {
                value.clone()
            };
            let focus_act = Rc::clone(&act);
            body = body.child(
                div()
                    .id(SharedString::from(format!("dialog-field-{index}")))
                    .flex()
                    .flex_col()
                    .gap_1()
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
                        shown,
                        active,
                    )),
            );
        }
    } else if dialog.has_input() {
        let at = dialog.caret().min(dialog.text.len());
        let selected = dialog.selection().and_then(|(start, end)| {
            // Границы в модели — байтовые позиции UTF-8; не режем текст, если они неверны.
            (end == at).then_some((
                dialog.text.get(..start)?,
                dialog.text.get(start..end)?,
                dialog.text.get(end..)?,
            ))
        });
        if let Some((head, selection, tail)) = selected {
            let text = div()
                .flex()
                .flex_row()
                .child(head.to_string())
                .child(div().bg(fade(palette.accent, SOFT_ACCENT_FILL)).child(selection.to_string()))
                .child(format!("▏{tail}"));
            body = body.child(framed_input(palette, input_border, radius_control, text, true));
        } else {
            let (head, tail) = dialog.text.split_at(at);
            body = body.child(framed_input(
                palette,
                input_border,
                radius_control,
                format!("{head}▏{tail}"),
                true,
            ));
        }
        if matches!(dialog.kind, DialogKind::Transfer { .. }) {
            let toggle_act = Rc::clone(&act);
            let hover = fade(palette.accent, SOFT_ACCENT_FILL * 0.6);
            body = body.child(
                div()
                    .id("transfer-policy-row")
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .min_h(px(ROW_HEIGHT))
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
                            .text_color(palette.text)
                            .child(dialog.transfer_policy_label()),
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
                    .min_h(px(ROW_HEIGHT))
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
                .min_h(px(ROW_HEIGHT))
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
                    let shown = if cursor {
                        format!("{text}▏")
                    } else if text.is_empty() {
                        "—".to_string()
                    } else {
                        text.clone()
                    };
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
                            shown,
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
            let primary = is_primary_choice(dialog.kind, choice);
            let mut button = theme_button(
                format!("dialog-choice-{}", choice.id()),
                choice.title(),
            )
            .disabled(disabled);
            if destructive {
                button = if primary {
                    button.danger()
                } else {
                    button.danger().outline()
                };
            } else if primary {
                button = button.primary();
            } else {
                button = button.outline();
                if active && !disabled {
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
        .px_3()
        .py_2()
        .bg(palette.chrome)
        .border_t_1()
        .border_color(palette.border)
        .flex_wrap()
        .justify_end()
        .gap_2()
        .children(buttons);

    modal_shell(palette, overlay, radius_surface, header, body, Some(footer))
}

/// Модальная палитра команд (`Ctrl+Shift+P`) — та же поверхность и `overlay`, без угловых `px(24)`.
pub(crate) fn palette_layer<V: 'static>(
    shell: &Shell,
    palette: Palette,
    cx: &mut Context<V>,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
    on_pick: impl Fn(&mut V, tn_core::command::Command, &mut Context<V>) + 'static,
) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
    let state = shell.palette()?;
    let theme = cx.theme();
    let overlay = theme.overlay;
    let input_border = theme.input;
    let radius_control = theme.radius;
    let radius_surface = theme.radius_lg;

    let header = header_bar("Палитра команд".to_string(), palette, Some(Rc::new(on_close)), cx);
    let mut body = div()
        .max_h(px(DIALOG_BODY_MAX_HEIGHT))
        .overflow_y_scrollbar()
        .px_3()
        .py_2p5()
        .flex()
        .flex_col()
        .gap_2()
        .child(framed_input(
            palette,
            input_border,
            radius_control,
            format!("{}▏", state.query),
            true,
        ));

    let on_pick = Rc::new(on_pick);
    let matches = shell.palette_matches();
    let mut list = div().flex().flex_col().gap_0p5().overflow_y_scrollbar();
    for (index, item) in matches.iter().take(12).enumerate() {
        let active = index == 0;
        let command = item.command;
        let pick = Rc::clone(&on_pick);
        let hover = fade(palette.accent, SOFT_ACCENT_FILL * 0.6);
        list = list.child(
            div()
                .id(format!("palette-row-{index}"))
                .flex()
                .flex_row()
                .items_center()
                .min_h(px(ROW_HEIGHT))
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
                .child(format!("{}. {}", index + 1, item.title)),
        );
    }
    body = body.child(list);
    Some(modal_shell(
        palette,
        overlay,
        radius_surface,
        header,
        body,
        None,
    ))
}

/// Модальный экран привязок клавиш — та же поверхность и `overlay`.
pub(crate) fn keys_layer<V: 'static>(
    shell: &Shell,
    palette: Palette,
    cx: &mut Context<V>,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
    on_select: impl Fn(&mut V, isize, &mut Context<V>) + 'static,
) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
    let state = shell.keys_screen()?;
    let theme = cx.theme();
    let overlay = theme.overlay;
    let input_border = theme.input;
    let radius_control = theme.radius;
    let radius_surface = theme.radius_lg;

    let header = header_bar("Горячие клавиши".to_string(), palette, Some(Rc::new(on_close)), cx);
    let prompt_muted = state.capturing;
    let prompt = if state.capturing {
        "нажмите новую клавишу (Esc — отмена)".to_string()
    } else {
        format!("{}▏", state.query)
    };
    let mut body = div()
        .max_h(px(DIALOG_BODY_MAX_HEIGHT))
        .overflow_y_scrollbar()
        .px_3()
        .py_2p5()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            framed_input(
                palette,
                input_border,
                radius_control,
                prompt,
                true,
            )
            .when(prompt_muted, |this| this.text_color(palette.text_muted)),
        );

    let on_select = Rc::new(on_select);
    let rows = shell.keys_rows();
    let mut list = div().flex().flex_col().gap_0p5().overflow_y_scrollbar();
    // Сохраняем строки перед выбранной, вместо того чтобы обрезать список на курсоре.
    let start = state.selected.saturating_sub(6).min(rows.len().saturating_sub(12));
    for (index, row) in rows.iter().skip(start).take(12).enumerate() {
        let row_index = start + index;
        let active = row_index == state.selected;
        let delta = row_index as isize - state.selected as isize;
        let select = Rc::clone(&on_select);
        let hover = fade(palette.accent, SOFT_ACCENT_FILL * 0.6);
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
                .min_h(px(ROW_HEIGHT))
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

/// Модальное окно хода операции: текущий файл, две полосы и кнопка «Остановить» (`FM-43`).
pub(crate) fn progress_layer<V: 'static>(
    job: &tn_shell::Current,
    palette: Palette,
    cx: &mut Context<V>,
    on_stop: impl Fn(&mut V, u64, &mut Context<V>) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let theme = cx.theme();
    let overlay = theme.overlay;
    let radius_control = theme.radius;
    let radius_surface = theme.radius_lg;

    let title = if job.moving {
        "Перемещение"
    } else {
        "Копирование"
    };
    let header = header_bar(title.to_string(), palette, None, cx);

    let file_name = job.current_file.as_deref().unwrap_or("подсчёт…").to_string();
    let file_pct = crate::gui::percent_of(job.file_done, job.file_total).unwrap_or(0);
    let total_pct = crate::gui::percent_of(job.bytes_done, job.bytes_total)
        .or_else(|| crate::gui::percent_of(job.files_done as u64, job.files_total as u64))
        .unwrap_or(0);
    let (overall_done, overall_total) = if job.bytes_total > 0 {
        (job.bytes_done, job.bytes_total)
    } else {
        (job.files_done as u64, job.files_total as u64)
    };

    let body = div()
        .px_3()
        .py_2p5()
        .flex()
        .flex_col()
        .gap_2()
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
        .px_3()
        .py_2()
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
        header,
        body,
        Some(footer),
    )
}

