---
title: Themes and colors
summary: How a Helix theme becomes Explorer's colors: the generated table, the three kinds of color, and the precomputed token colors.
refs: src/tui/theme.rs, HelixTheme, Ui, Color, color_for_scope, token_color, TokenKind, scopes, themes/themes.rs, is_light, theme_names_of
---

`src/tui/theme.rs` turns a bundled Helix theme into the colors Explorer paints with. `include!("../../themes/themes.rs")` compiles the generated theme table in and must never be edited by hand; `HelixTheme` parses one theme and its inheritance chain, and `from_name` caches the built result, since parsing takes a fraction of a millisecond that a live theme preview cannot afford on every frame.

`Color` is `Rgb`, `Ansi(u8)` or `Default`, because a Helix theme names a color three ways and each reaches the screen differently: a hex value is painted as is, one of the sixteen is a terminal palette index, and `default` means the terminal's own choice regardless of the pane's background.

`Ui` names one field per Explorer surface role (background, selection, line numbers, matched text, error, warning, status bar, prompt, scrollbar, overlay…), each documenting which theme keys it reads. `Ui::overlay` is the surface of every modal, which have no frame: the first of the popup, menu, statusline and prompt backgrounds that is not `background`, since ten bundled themes give `ui.popup` the background color and a frameless modal would vanish. `every_bundled_theme_paints_a_visible_modal` guards it. `color_for_scope` walks a dotted scope's parents and falls back to `ui.text`; it never returns "no color". `token_color` can: it returns `None` when the theme styles none of the token's scopes.

`token_colors` is resolved once, at `build`: an array indexed by `TokenKind`'s discriminant, filled from the first scope in `kind.scopes()` the theme styles, most specific first, so painting a span is an array read rather than a chain of string lookups per frame.

`is_light` reads the brightness of `ui.background`, else the opposite of `ui.text`'s: names cannot tell, many light themes lack "light". A theme with neither in RGB uses the terminal's colors and is `None`. `theme_names_of` splits the bundled themes once (about 55 ms, cached) for the theme picker, with the `None` ones on both sides.
