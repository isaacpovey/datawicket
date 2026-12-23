# T08 UI kit and app shell

**Needs:** T01. **Owns:** `crates/ui`, `crates/app` shell files.

## Goal

The frame every screen sits in, and an app that keeps running with no windows. See `03-ui.md` and `spikes/background-app`.

## First

Check notifications. Make a minimal `.app` bundle with an ad hoc signature and call `cx.show_system_notification`. If macOS does not deliver it, write down why in `02-security.md` and use the menu bar count alone until T27 has a signed build.

## Build

`datawicket-ui`
- Theme from the token table, dark and light, mapped onto gpui-component's theme so its widgets match.
- Bundled Inter and JetBrains Mono.
- Icons as embedded SVG: the 16 px set in `mockups/design-kit.py`, and the PostgreSQL and MongoDB logos from Simple Icons (CC0; mention the trademark owners in `NOTICE`).
- Components: button (primary, plain, quiet, danger, with shortcut), segmented control, three-way Allow / Ask / Deny control, picker chip, pill, `ConnectionLabel`, key-value list, tab, status row with check, empty state, error state.
- A gallery window behind `--gallery` that shows each one in every state.

App shell
- Window with sidebar, tabs, content, details panel and footer. Sizes and open tabs are kept while the app runs. T15 saves them, because the store comes later.
- Tabs implement a small `View` trait: title, logo, environment, `can_close`, render.
- Native menu bar and the shortcuts in `03-ui.md`, as GPUI actions.
- `QuitMode::Explicit`. Last window closed: `ActivationPolicy::Accessory`. Window opened: `Regular`, then activate.
- `--background` starts with no window.
- Menu bar icon (`icon/glyph.svg`, as a template image) with the menu in `03-ui.md`.
- Tokio runtime started in `main`. `Bridge` type: send a future to Tokio and receive its result or stream on the UI thread.
- Only one copy runs. A second launch asks the first to open a window.

## Done when

- [ ] Gallery screenshots match the mock-ups, both themes.
- [ ] Closing the last window leaves the app running at 0% CPU. Opening it again from the Dock, the menu bar and a second launch all work.
- [ ] Every control is reachable by keyboard with a visible focus ring.
