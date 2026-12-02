---
name: family-ui
description: >-
  Presentation rules for the family's desktop apps (Total Navigator, Copirust, 7ruzt and whatever
  comes next). Load before the first line of layout and before any visual change: the window and its
  bands, dialogs, menus, panes, lists, tables, property sheets, buttons, spacing and density, row
  states, focus, labels, numbers in columns. Not needed for tasks without pixels (engine, protocol,
  file operations). Russian-language tasks about окно, диалог, список, панель and свойства are the
  same skill.
---

# Family UI: what a desktop window looks like

One document for the whole family. It is not about a single app and not about a browser page: the
family is **desktop programs with dense layout**, where the window is filled with work rather than
air, and nothing on screen exists just to be liked.

**This file is the family's single switch.** It lives with the theme, so a look change is a change
here: the day the family decides on animation, glass or a loud accent, the rule is rewritten in this
document first and every product picks it up — none of them keeps its own opinion.

## 0. How to use this

- **Numbers come from the theme, not from this page and not from memory.** Colours, text size,
  density, radii, focus and shadow are tokens of the family theme `gpui-kit-theme`
  (`https://github.com/chaosconqezt/gpui-kit-theme`); the revision is the one pinned in the project's
  manifest. The monospace size is the framework default and the layout grid belongs to the project;
  this page carries token names and the rules for using them.
- **Each project has its own layer.** Where a thing lives, which tests and which protocol check it —
  in the project's local documents. This file deliberately names no application crate, file or test;
  it names only the shared theme crate and its tokens.
- **Disputed points are a question to the human.** A new rule goes into this document first, then
  into code; a rule without a check is a wish, so every section says how it is caught.

## 1. One text size, one font, one density

- The interface has a single text size — `TEXT`; there is no second, smaller size for captions. The
  monospace size is the framework default, not a family token: code blocks are not tied to the body
  rem, so a text-scale change does not enlarge every listing twice.
- Do not restate the theme scale (`text_sm`, `text_xs`, `small`, `medium`): if a size is needed,
  there is a token for it.
- Colour is a palette role only (`palette.text`, `palette.border`, …). There is not a single hex
  literal in the interface: a project never grows a second palette.
- One density for every window: list row `ROW_HEIGHT`, control `CONTROL_SIZE`, action bar
  `TOOLBAR_CONTROL` with its glyph `TOOLBAR_ICON`. Row height and toolbar control stay in rem, so the
  system text scale grows the window instead of clipping labels; `CONTROL_SIZE` is the compact
  `Size::Small` step.

## 2. Tokens: read them here

The values below are **what the theme holds right now**; the source is the theme's token file, not
this table. Take the name from the table and the number from the token.

| Token | What it is |
|---|---|
| `TEXT` / `TEXT_REMS` | the single interface text size (0.875 rem of the derived window base, i.e. the Windows UI size + 1 px) |
| `ROW_HEIGHT` / `ROW_HEIGHT_REMS` | row pitch for lists and tables (1.75 rem) |
| `CONTROL_SIZE` | control size: `Size::Small` across the family |
| `TOOLBAR_CONTROL`, `TOOLBAR_ICON` | icon-only action-bar control and the glyph inside it (rem) |
| `MARK_BAR`, `MARK_SLOT` | mark strip and its slot together with the gap |
| `CURSOR_BAR` | optional accent bar beside the cursor row; the row itself is filled, so the bar is a secondary cue |
| `PANE_UNDERLINE` | underline of the active pane header |
| `RADIUS_CONTROL` | radius of ordinary controls (4) |
| `RADIUS_SURFACE` | radius of larger surfaces: dialogs, popovers (6) |
| `FOCUS_RING` | glow ring around a focused control: **off** — focus is a tinted border |
| `SHADOW` | decorative shadows: **off** |

There are exactly two radii — control and surface; a third one, "half the height", does not exist.

## 3. Surfaces and edges: steps, not one colour

The background is a **ladder of roles**. Painting everything in one colour is the most common reason
a dialog merges with the body:

| Role | What it paints | Where on the ladder |
|---|---|---|
| `window` / `content` | window background and the backing of a list or table | the bottom step; the system light palette separates the white file backing from the `#F3F3F3` window chrome |
| `chrome` | headers: column heads, sidebar, tab strip, status bar | one step off the window; in the system light palette it is `#F3F3F3` (equal to the window when Windows reports that gray), darker in the family light document |
| `title_bar` | the title bar of the **active** window | its own step, not a continuation of the header; an inactive window falls back to `chrome` |
| `panel` | pane inside the window and the dialog body | one step off `chrome`; darker in light mode in both the system palette and the family document |
| `control` / `control_hover` | buttons and non-text controls | one step off `panel` |
| `input` | border of a text field | the `border` step; the field surface itself is `content`, never "transparent on a panel" |
| `row_alt`, `row_hover`, `row_selected` | list rows: alternation, hover, system selection | body steps |
| `border` | one-pixel separator and outline | **its own step**, not "the same hover" |
| `window_border` | the outer edge of a window | a touch stronger than `border` — and only it |
| `overlay` | dimming under a modal layer | a translucent role, not a shadow and not a blur |
| `popover` | fill of a menu, popover or dropdown | the same step as `panel` |

The framework's list/table selection is a separate role, `framework_selection`; `row_selected` is
the family/system selection. Use `framework_selection` when the framework paints the normal
foreground over the active row.

Do not recompute steps by eye: "one step darker or lighter" means the neighbouring role in this
table, not a tweaked lightness. No own hex, no "a bit lighter", no second palette (§1).

Rules:

- **A dialog, menu or popover sits one step above the body** — its fill is `panel` or `control`, not
  `content`.
- **Every floating layer is outlined with a one-pixel border on the whole perimeter** — dialog, menu,
  popover, dropdown. A step alone is not enough: a popover over a pane of the same colour merges into
  one blob, and `popover` in the theme *is* `panel`.
- **Under a modal dialog the parent window is dimmed** with the `overlay` role (a translucent theme
  role). This is not a shadow and not a blur: the dialog detaches from the backing while the window
  stays a window.
- **The app window has a one-pixel outer edge** in the `window_border` role: two dark windows
  stacked on each other otherwise glue into a single black rectangle.
- **A text field and a secondary button must carry a `border` outline at rest.** A `control` fill
  next to a `panel` is almost invisible, and a field filled with `content` has no edge of its own:
  both need the outline. A borderless transparent field is forbidden: it dissolves into the body.
  For a text field that outline is the `input` role; a secondary button uses `border`. In focus the
  outline takes the accent colour (§13: `FOCUS_RING` is off, focus is a border, not a glow).
- **Text inside a field is ordinary `palette.text`.** Muted (`text_muted`) is for the placeholder
  and for the disabled state only: a value the user typed always reads as a value. The family has no
  second opacity token; the framework derives the disabled look.
- An edge is always one pixel. Thicker is already a decorative frame, and there are none.
- Background and accent may come from the system (`Overrides`), but the ladder stays a ladder: a dark
  window stays dark, a light one stays light.

## 4. Grid, scrolling, hit target

- One grid step for the whole window, chosen by the project: every distance and size is a multiple
  of it. The theme's `ROW_HEIGHT` and `CONTROL_SIZE` are the anchors; a local "17 px so it fits" is a
  hack that breaks at another scale.
- Dense: rows follow each other without "breathing room"; the inset inside the window is the same on
  the left and on the right, from header to footer.
- The window is filled with work top to bottom: no cards, tiles, large empty paddings or vertical
  centring for beauty.
- A table keeps its label on the left and the value on the right in one column. The label column is
  as wide as the longest label, not as wide as the window.
- **Every list owns its own scroll region.** A window that scrolls as a whole is a sign the layout
  was not finished.
- Scrolling moves whole rows: the last row never hangs half-visible.
- A hit target is never smaller than a row: a row is `ROW_HEIGHT`, a button is `CONTROL_SIZE`.

## 5. The window: four bands top to bottom

```
header   name + actions (what can be pressed)
banner   abnormal only: changed on disk, an error, a lost connection
body     content: rows, text, picture
footer   facts: position, size, encoding, mode, state
```

Facts live **only** in the footer, actions **only** in the header. The window title is the name of
the subject plus a "changed on disk" flag — not the size, not the encoding: one value never hangs in
two places.

A new window opens **centered over the window it was called from** — never in a corner of the screen,
never at the mouse pointer, never at the last position of some other window. "Centered" means the
parent's client area: the parent's display decides which screen it is, and a parent smaller than the
child clamps the child inside itself instead of letting it hang off the edge. Size comes from the
content within a minimum and a maximum — a dialog with one fixed width lies on a wide body and floats
on a narrow one, so it reads as pasted on rather than belonging. A dialog drawn inside the parent's
window is a layer, not a window (§16), and it is centered by the same rule. Dialogs of equal rank
never open offset from each other "so they can be told apart".

## 6. Dialog and buttons

- The primary action comes first in the button strip, cancel next to it; the order is the same in
  every dialog. The reverse order is not introduced even in one window — muscle memory lies.
- The button strip is its own strip under the body, pushed to the right, `CONTROL_SIZE` high, with
  the same gap from the body. There are no buttons inside the form: `Enter` in a field is the
  primary action.
- The primary action is **disabled** while there is nothing to apply (empty form, untouched value).
  Not "press it and get an error", but "it cannot be pressed, and it is visible why".
- A disabled control is excluded from pressing entirely: neither mouse nor `Enter` reaches it.
- `Esc` cancels in any layer and closes exactly one layer; focus returns to where the dialog was
  opened from.
- A button is a word, not an icon, when the action has a name. An icon only where the word does not
  fit (header, toolbar).
- A secondary button is told apart by a `border` outline, not by its fill alone: next to a field or
  on a dialog body a fill is barely readable (§3).

## 7. List rows: three independent channels

Cursor, mark and pane focus are different things and never mix. A row has five named states:
`normal`, `hover`, `marked`, `cursor_inactive`, `cursor_active`. The two cursor states share the
same fill by design; the pane header carries the difference.

- **The cursor owns the fill.** One row filled with the accent — the same in the active and in the
  inactive pane; the cursor does not fade when focus leaves.
- **The mark owns the text and the strip.** The name takes the `mark` colour plus a `MARK_BAR` strip
  in the `MARK_SLOT`; the row keeps its normal fill. A list of marks must read as a list, not as a
  wall of tint.
- The cursor does not erase a mark (the strip stays), a mark does not erase the cursor (the fill
  stays).
- **Focus is shown by the pane header** — a `PANE_UNDERLINE`. Rows are not repainted for focus: the
  cursor fill and the row text are the same in both panes.
- An inactive pane is not dimmed row by row: the pane header is the only focus signal.
- Hover is a barely visible hint, not a second accent: Commander-style lists live without hover at
  all.
- Row colours come through the roles (`row_background`/`row_foreground` from the `cursor`, `marked`
  and `hover` flags; `active` is for the pane header, not the row), never assembled from palette
  fields on the spot.

## 8. The value is the control

- A row shows its value **with itself**: a checkbox is both the value and the switch; a date is the
  date, not "Change ☐" next to a field. There is no second column with the same value.
- There is no separate "leave unchanged" entry: an untouched row already means "do not change".
  Only touched rows are written.
- When several values are in play, a switch has three states: `yes` / `no` / `mixed`. A click on
  `mixed` gives `yes`, the next one gives `no`.
- Editing happens in place, in the row itself, not in a separate "new value" field.
- A checkbox is **drawn** as a control, not typed as a character: `✓`/`☐` as text drifts off the
  baseline and misses the mouse. The textual `[x]`/`[ ]` belongs to the text protocol, not to the
  window.

## 9. Properties: system and manager in separate groups

Two groups, never mixed:

| Group | What it is |
|---|---|
| **System** | what the OS reports and the product only shows: type, size, dates, attributes, owner, link target |
| **Manager** | what only the product knows: path in the pane, mark, filter match, volume |

- What the platform does not support is **absent** from the list — not greyed, not "unavailable",
  simply absent.
- Property plugins and external handlers are not invented: while they do not exist, they are not in
  the list either.
- The name of the subject is not repeated as a row — it lives in the window title.

## 10. Numbers, dates, counters

- Numbers are right-aligned with one digit width (tabular figures when the font has them):
  otherwise columns dance from row to row.
- The unit of measure lives in the column label or in the header, not in every cell.
- A date has one form across the product; a relative time ("5 minutes ago") only where freshness is
  the point and the exact value sits nearby.
- Size and count are not abbreviated differently within one window: one scale per product.
- A counter of marked items belongs in a label or in the footer, not in a banner row of its own.

## 11. Text that runs away

- A label is clipped to its column width, a value to its own; clipping is always visible.
- A path is clipped **from the start** (`…/long/tail`): the tail matters more, that is what people
  search for.
- Wrapping by words is allowed for values only, and a wrapped row grows by a whole grid step, never
  by half.
- Input never drifts: the caret stays visible and the text scrolls inside the field.
- There is no horizontal scrollbar: what does not fit is clipped and said in words.

## 12. Icons

- An icon comes from the framework's set (`IconName`) only; the theme supplies the folder/file
  colour roles, not a second icon set. Emoji are not used in the interface or in labels: in text
  mode they break the width, in a window they read as foreign.
- Letter marks (`RO`, `RW`, `a r h s`) are fine: they are labels, not icons.

## 13. Keyboard and focus

- `Tab`/`Shift+Tab` move through rows and fields, `Space` toggles.
- `Esc` closes exactly one layer and nothing deeper.
- The mouse is not the only way: every action has a key.
- Focus is always visible — as a tinted border (`FOCUS_RING` is off, there is no glow ring). Without
  visible focus `Tab` walks through invisible places.
- A hidden layer does not exist for the mouse or `Tab`: what is not shown catches neither a click nor
  focus. Something "hidden" by transparency eats the press of a button underneath — and that reads
  as "the buttons moved".

## 14. States

Empty, busy and error are three different looks and are not confused:

- **empty** — "nothing here yet", not an error: calm colour, no red;
- **busy** — progress or a counter is visible, the work can be cancelled, the window answers keys;
- **error** — a machine code, not the OS wording; the window stays in the state the error came from
  and never "applies halfway".

A control has five states and every one of them is visible: rest, hover, press, disabled, focus.
Focus is an accent border; a disabled field and its text are dimmed, but the value stays readable.
The family has no separate disabled colour: the framework derives it from the control and text roles.
Long work does not run on the interface thread and is visible as a counter or a bar.

## 15. Label language

- One interface language with one form of address; no English buttons (`Ok`, `Apply`, `Cancel`).
- Error and protocol codes stay Latin: that is machine language and is not translated.
- A label says what will happen, not what the mechanism is called.

## 16. Layers: order without shadows

```
dialog     takes the whole input
flyout     dropdown, palette, menu
band       banner, search bar
body       panes, text, picture
footer     facts and captions
```

The order is about what matters and what takes the input, not about a shadow. A layer is visible by
**a one-pixel border and the dimming under a modal** (§3); if it is not visible with those either,
the layout is missing a surface step or an order, and the layout fixes it.

## 17. What we do not do

These are decisions recorded in this document, not eternal truths: changing any of them means
editing this file first, then the theme and the code.

- No shadows as a layer marker, no "elevation" through shadow, no background blur (Mica/Acrylic/
  Smoke), no gradients, no "glass".
- No rounding for beauty: there are two radii, a third is not introduced; no pills and no "capsules".
- No dialog pinned to a corner of its parent and no single fixed width for every dialog: a new window
  is centered over the parent and sized by its content (§5).
- No transition animations on every change, no hover lifts, no pulses, skeletons or spinners: a window
  appearing is not an attraction, busyness is a counter or a bar. (The theme still maps the
  framework's `skeleton` colour for completeness; no family view uses it.)
- No second palette and no literal colours; no own number instead of a token; no own font and no
  second text size.
- Nothing "disabled grey" when it could be absent instead; no "leave unchanged" entry where an
  untouched row already means "do not change".
- No borderless transparent text fields or secondary buttons: without an outline they dissolve into
  the body (§3).
- No custom title bar over the theme's one.
- No copying a foreign dialog one to one: take the minimum in meaning, invent the form yourself.

## 18. How it is checked

| What | Caught by |
|---|---|
| text size, font, literal colours | mechanically: the project's rule tests over view sources |
| text, mark-strip and icon contrast | theme thresholds: text 4.5, strip 3.0, icon 3.0 |
| the cursor stays near the accent in hue and is not grey | theme thresholds: hue distance ≤ 25, chroma ≥ 0.10 |
| a mark name is distinguishable from ordinary text | CIEDE2000 ≥ 20 |
| the five row states (the two cursor states share the fill) | palette dump over `ROW_STATES` |
| density, grid, bands, button strip, long text, focus | a human with the project's checklist |
| border on a field and a secondary button, border on a floating layer, dimming under a modal, the window's outer edge | a human: two windows stacked, and a menu over a pane of the same colour |
| window geometry in characters | the project's protocol door, when it has one |

A rule that cannot be checked mechanically must say **what to look at by eye**. A new kind of
breakage is written into the project's list of common breakages, not remembered.
