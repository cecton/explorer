---
title: A scrollbar drag outlives the event that started it
summary: Which pointer events a scrollbar claims, and why a drag outlives the event that started it.
refs: src/tui/widgets/scrollbar.rs, Scrollbar::takes, Scrollbar::handle, Track
---

A press, drag or wheel on a bar becomes a scroll target through `Scrollbar::handle`, and `Scrollbar::takes` decides which pointer events the bar claims at all. A drag outlives the event that started it. A release goes to whatever the pointer is over, so a drag released over the next pane never ends here. `takes` drops a drag on the next press, since a held button cannot be pressed again, and judges the press by where it landed. A drag still on takes every pointer event; a resting bar is bound to its column and rows.
