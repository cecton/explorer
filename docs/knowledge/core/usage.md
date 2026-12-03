---
title: Subscription and key usage
summary: What is remembered about subscription spend and key credit, what polls it, and why an OpenRouter entry with no money paints nothing.
refs: src/usage.rs, Usage, blocked_until, fetch, polls_the_key, entry, money_pieces, KeyMoney, Alert, UsageWindow, src/tui/app/status_bar.rs, poll_openrouter_usage, src/agent/mod.rs, report_usage
---

`src/usage.rs` remembers how much of each subscription is spent, in `<data_dir>/usage.json`, keyed by endpoint name: a subscription is the same in every repository, so this file is not per repository. A `Usage` holds `UsageWindow`s (a `Span` of five hours, a week or a month, a percentage and when it resets) and, for an OpenRouter key, a `KeyMoney`: spent, limit, what is left, reset cadence, and the account's `Credit` when the key has no limit. Money is kept in integral micro-dollars.

`fetch` asks each provider's own path — `usage` for OpenCode Go, `usages` for Kimi, `users/me/plan/usage-limits` for Cline, `key` and `credits` for OpenRouter; a plain OpenAI endpoint reports nothing. A `claude-code` endpoint reports its windows from what the CLI streams.

`entry` is what the status bar paints, chosen by provider: OpenRouter shows `money_pieces`, every other endpoint its windows. `money_pieces` answers `None` when the key holds no money, so an old OpenRouter record paints **nothing** rather than a bare label; falling back to windows would show a label with no figure.

The 60 s `UsagePollDue` signal polls only where `polls_the_key` is true (`poll_openrouter_usage`, via `report_usage`); a turn also reports usage when it ends. A window past its reset reads as 0 %.

`Usage::blocked_until` is the gate a new turn passes: when the endpoint can be used again, or `None`. The latest reset among windows at 100 % wins. A used-up window with no known reset never blocks (subscription usage refreshes only after a turn, so waiting would never end). A spent OpenRouter key limit blocks for a 15-minute probe.

Each piece carries an `Alert`. A window is judged by projected pace (`UsageWindow::alert`): elapsed time floored at 10 % of the span (a month is 30 days), percent over that share is the projection; error from 100, warning from 95. A window with no known reset, and OpenRouter money, use absolute thresholds: warning from 75 %, error from 90 %.
