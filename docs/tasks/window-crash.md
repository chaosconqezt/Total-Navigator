# Карточка: падение `F3`/`F4` — «cannot update NavigatorRoot while it is already being updated»

**Зачем:** окна просмотра и правки открываются и закрываются без паники.

## Адреса

| Файл | Что смотреть | Строки |
|---|---|---|
| `crates/tn-ui/src/gui.rs` | `sync_windows`, `apply_windows` | ~1037–1110 |
| `crates/tn-ui/src/windows.rs` | `ViewerWindow::new`, `render`, `key` | ~94–200 |
| `crates/tn-ui/src/windows.rs` | `open_viewer`, `open_editor` | ~760–789 |

## Причина (уже установлена, не переоткрывать)

`sync_windows` ставит `cx.defer`, и внутри него делает `root.update(|this, cx| this.apply_windows(cx))`,
а `apply_windows` зовёт `open_viewer` → `open_window` → создание окна **внутри обновления**
`NavigatorRoot`. Первый кадр нового окна читает модель — и паника.

Правило: `open_window` вызывается **вне** любого `root.update`, с голым `&mut App`.

## Что сделать

1. В `apply_windows` не принимать `&mut Context<NavigatorRoot>`; сделать свободную функцию
   `fn apply_windows(root: Entity<NavigatorRoot>, app: &mut App)`.
2. Порядок в `defer`:
   1. `let (want_viewer, want_editor) = { let r = root.read(app); … };`
   2. **вне update**: `let handle = windows::open_viewer(app, root.clone());`
   3. короткий `root.update(app, |r, _| r.viewer_window = handle);`
3. Закрытие: сначала `let handle = root.update(app, |r, _| r.viewer_window.take());`, потом
   `handle.update(app, |_, w, _| w.remove_window())` — тоже вне update модели.
4. `windows.rs`: конструктор окна не трогает `Window` (никакого `window.focus`), фокус — в `render`.
5. `on_window_should_close` оставить как есть: там `cx.defer` уже правильный.

## Чего не трогать

- логику `send_key` и модель `tn-shell`; паника не в них;
- `windows_queued` и `*_failed`: они против зацикливания, пусть остаются.

## Проверка

```bash
cargo check -p tn-app --features gui
cargo clippy -q -p tn-ui --features gui
```

## Приёмка

- [ ] `F3` → окно; `Esc` → окно и слой закрыты; пять циклов подряд — паники нет.
- [ ] `F4` → окно правки; `F2` пишет файл; `Esc` закрывает.
- [ ] Закрытие крестиком окна закрывает и слой в модели (панели больше не «смотрят в файл»).
