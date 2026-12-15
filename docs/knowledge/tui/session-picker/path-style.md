---
title: Compact paths: PathStyle and ProjectPath
summary: How a root becomes its one compact text, used by the picker list, the top bar and the terminal title.
refs: src/util/path_style.rs, PathStyle, ProjectPath
---

`PathStyle` (in `AppState::path_style`, built from the config and `$HOME` at startup, both canonical) classifies a root into `ProjectPath`: `Project(rel)` below the projects directory, `Home(rel)` below home, else `Other(abs)`. Whole components only, so `~/repos-old/x` is not `-old/x`; projects are tried first, and the projects directory itself is `Home`.

`Display` gives `rel`, `~/rel` or `~`, or the absolute path. That text is the only compact form: the list, the top bar and the terminal title all use `PathStyle::display`, so they cannot disagree. `Ord` is kind first (Project, Home, Other), then case-insensitive.

`projects "<dir>"` in `config.kdl` is expanded with `~`. When it starts with `~` and no home directory is known, it is ignored with a `tracing::warn!` rather than kept as a relative path that would match the wrong thing.
