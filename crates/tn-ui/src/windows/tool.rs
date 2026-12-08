use super::*;

/// Базовая ширина окна инструмента — в один шаг с карточкой диалога.
const TOOL_WINDOW_WIDTH: f32 = 480.0;
const TOOL_WINDOW_WIDE: f32 = 520.0;

fn tool_window_size(dialog: Option<&tn_core::dialog::Dialog>) -> (f32, f32) {
    let Some(dialog) = dialog else {
        return (TOOL_WINDOW_WIDTH, 260.0);
    };
    let wide = dialog.has_rows()
        || matches!(
            dialog.kind,
            tn_core::dialog::DialogKind::MassRename | tn_core::dialog::DialogKind::CompareTransfer
        );
    let width = if wide { TOOL_WINDOW_WIDE } else { TOOL_WINDOW_WIDTH };

    let mut height: f32 = 34.0 + 44.0 + 20.0; // шапка + футер + отступы тела
    let prompt_lines = dialog
        .prompt
        .split('\n')
        .filter(|line| !line.is_empty())
        .count();
    let preview_below = matches!(dialog.kind, tn_core::dialog::DialogKind::MassRename);
    if !preview_below && prompt_lines > 0 {
        height += prompt_lines.min(6) as f32 * 20.0 + 6.0;
    }
    if dialog.is_form() {
        let fields = dialog.field_labels().len().max(1);
        height += fields as f32 * 52.0;
        if preview_below && prompt_lines > 0 {
            height += prompt_lines.min(6) as f32 * 18.0 + 22.0;
        }
    } else if dialog.has_input() {
        height += 34.0;
        if matches!(dialog.kind, tn_core::dialog::DialogKind::Transfer { .. }) {
            height += 32.0;
        }
    }
    if matches!(
        dialog.kind,
        tn_core::dialog::DialogKind::Pick | tn_core::dialog::DialogKind::Outline
    ) && !dialog.pick_items().is_empty()
    {
        height += dialog.pick_items().len().min(10) as f32 * 26.0 + 10.0;
    }
    if dialog.has_rows() {
        height += dialog.rows().len().min(10) as f32 * 30.0 + 24.0;
    }
    // Список сравнения: строки длинные (путь, размер, дата), а тело
    // окна скроллится — высоте хватает десяти видимых строк, как у `Pick`.
    if matches!(dialog.kind, tn_core::dialog::DialogKind::CompareTransfer) {
        height += dialog.compare_lines().len().min(10) as f32 * 26.0 + 10.0;
    }
    (width, height.clamp(185.0, 520.0))
}

/// Окно инструментального диалога: один слот — одно окно ОС.
/// Содержание — общий `dialog_layer` по id слота; клавиши и решения — у `Shell`
/// через корень главного окна, как у `F3`/`F4`.
pub struct ToolWindow {
    root: gpui_kit::Entity<NavigatorRoot>,
    slot_id: u64,
    focus: FocusHandle,
    focus_initialized: bool,
    modal_was_open: bool,
    /// Смена модели обязана дойти до этого окна (как у окон текста).
    _root_changes: gpui_kit::Subscription,
    /// Активность окна: кадр при смене фокуса сам не приходит.
    _activation: gpui_kit::Subscription,
    /// Перехват `Tab`/`Shift+Tab` в форме внутри окна инструмента.
    _tab_interceptor: gpui_kit::Subscription,
}

impl ToolWindow {
    pub(super) fn new(
        root: gpui_kit::Entity<NavigatorRoot>,
        slot_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let root_changes = cx.observe(&root, |_, _, cx| cx.notify());
        let activation = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        let weak = cx.weak_entity();
        let tool_focus = focus.clone();
        let tab_interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            let modifiers = event.keystroke.modifiers;
            let Some(key) = crate::input::editor_tab_key(
                &event.keystroke.key,
                modifiers.control,
                modifiers.alt,
                modifiers.shift,
                modifiers.platform,
            ) else {
                return;
            };
            if !tool_focus.contains_focused(window, cx) || !window.has_focused_input(cx) {
                return;
            }
            let handled = weak
                .update(cx, |this: &mut Self, cx| {
                    let is_form = this
                        .root
                        .read(cx)
                        .shell()
                        .dialog_by_id(this.slot_id)
                        .is_some_and(|dialog| dialog.is_form());
                    if !is_form {
                        return false;
                    }
                    this.root.update(cx, |root, cx| {
                        if root.focus_tool_slot(this.slot_id) {
                            let _ = root.send_key(key);
                        }
                        cx.notify();
                    });
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        });
        // Крестик окна закрывает только этот слот — остальные инструменты живут.
        let closing = root.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            let closing = closing.clone();
            cx.defer(move |cx| {
                closing.update(cx, |root, cx| {
                    root.close_tool_slot(slot_id);
                    cx.notify();
                });
            });
            true
        });
        Self {
            root,
            slot_id,
            focus,
            focus_initialized: false,
            modal_was_open: false,
            _root_changes: root_changes,
            _activation: activation,
            _tab_interceptor: tab_interceptor,
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_focused_input(cx)
            && !event.keystroke.key.trim().eq_ignore_ascii_case("escape")
        {
            return;
        }
        let slot_id = self.slot_id;
        self.root.update(cx, |root, cx| {
            // Сначала слот — верхний (окно в фокусе), потом клавиша идёт обычным
            // путём главного окна. Модальный вопрос сверху клавишу не отдаёт.
            if root.focus_tool_slot(slot_id) {
                let _ = root.handle_press(&event.keystroke);
            }
            cx.notify();
        });
    }
}

impl Render for ToolWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self
            .root
            .read(cx)
            .shell()
            .dialog_by_id(self.slot_id)
            .cloned();
        // Как у F3/F4: когда диалог закрылся, фокус обязан вернуться корню,
        // иначе поле ввода диалога унесло фокус с собой, и клавиши некому ловить.
        let modal_open = dialog.is_some();
        let dialog_closed = self.modal_was_open && !modal_open;
        self.modal_was_open = modal_open;
        if dialog_closed
            || crate::input::should_focus_root(
                self.focus.is_focused(window),
                self.focus_initialized,
                modal_open,
            )
        {
            window.focus(&self.focus, cx);
        }
        self.focus_initialized |= self.focus.is_focused(window);
        let palette = gpui_kit_theme::active_palette(cx);
        let slot_id = self.slot_id;
        // Полоса заголовка окна — семейная тема, как у главного окна и `F3`/`F4`:
        // имя из модели, кнопки окна и перетаскивание ведёт компонент темы.
        // Закрытие окна ею — тот же `close_tool_slot`, что и крестик окна.
        let titlebar = crate::titlebar::title_bar(
            palette,
            window,
            dialog
                .as_ref()
                .map(|dialog| dialog.title.clone())
                .unwrap_or_default(),
            None,
        );
        let mut root_div = div()
            .size_full()
            .bg(palette.content)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .child(titlebar);
        if let Some(dialog) = &dialog {
            root_div = root_div.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(dialog_layer(
                        dialog,
                        slot_id,
                        palette,
                        window,
                        cx,
                        true,
                        move |this: &mut Self, action, cx| {
                            this.root.update(cx, |root, cx| {
                                root.apply_tool_dialog_action(slot_id, action);
                                cx.notify();
                            });
                            cx.notify();
                        },
                    )),
            );
        }
        root_div
    }
}

/// Открыть окно инструмента по id слота. `None` — платформа не дала окно;
/// диалог при этом остаётся жить слоем своей модели (как `F3`/`F4` без окна).
pub fn open_tool(
    cx: &mut gpui_kit::App,
    root: gpui_kit::Entity<NavigatorRoot>,
    parent: ParentWindow,
    slot_id: u64,
    title: &str,
) -> Option<AnyWindowHandle> {
    let (width, height) = {
        let r = root.read(cx);
        tool_window_size(r.shell().dialog_by_id(slot_id))
    };
    let options = open_options(parent, width, height, (380.0, 160.0), 16.0, title, cx);
    gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| ToolWindow::new(root.clone(), slot_id, window, cx))
    })
    .ok()
    .map(|(handle, _content)| handle)
}
