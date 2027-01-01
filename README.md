# Explorer

A terminal workspace for one git repository, built for a way of working where an AI
agent writes most of the code and the developer reads it, understands it and decides
what comes next.

Explorer puts what that work needs into one program: tiled windows, terminals, a fast
code reader, the git history, and a coding agent whose conversations form a tree instead
of a line. It does not edit text. Your editor does that, in a pane.

> A personal tool in early development. It is shaped by its owner's workflow, it changes
> without notice, and nothing is kept compatible from one version to the next.

## Why

Development tools are built around the editor, because typing code used to be the work.
With an agent it no longer is. The time goes into reading what was written, following
how the pieces connect, judging a design and choosing the next step. The editor becomes
something you open for a minute, and everything around it becomes the main thing.

Explorer is that "everything around it", designed as one tool instead of a window
manager, tmux, a file manager, `tig` and an agent CLI held together by habit:

- **Reading comes first.** Opening a file, following a symbol through the repository,
  marking the lines that matter and reading a commit are the primary actions, and they
  are instant. This is the one thing Explorer takes from an IDE: a language server,
  semantic colors, hover, go-to-references. It takes none of the editor. Real editing is
  delegated to helix, vim or whatever `$EDITOR` is, and Explorer will not grow an editor
  of its own.
- **One repository, one workspace.** Explorer starts from the nearest `.git` and
  everything in it belongs to that repository: its files, its terminals, its history,
  its conversations.
- **The whole repository in memory.** Every text file is loaded at startup and kept up
  to date by a file watcher, so opening, searching and jumping never wait for the disk.
- **Back to work in a second.** The layout, the open files and their scroll positions,
  the terminals, the highlights, the drafts of unsent prompts: all of it is saved per
  repository and restored at the next start.
- **You decide, the agent executes.** The agent explains and advises until you have
  decided, and only then changes the code, in a commit that stays linked to the request
  behind it.

## What is in it

### The workspace

Everything is a window: a file, a terminal, a git log, a diff, a conversation.
Windows live in one stack, and Explorer tiles them by itself: about 100 cells per column,
as many columns as the surface width over 100 rounds to, and at least one, each window a
full, a half, a third or a quarter of a column. Only a side-by-side diff takes two columns,
and while another window has the focus it gives one up rather than hide it or leave a blank.
There are no splits to manage. You resize a window, move it in the stack or send it to
the back, and the layout follows.

A stack usually holds more windows than a screen shows, so the view scrolls over it.
`Tab` and `Shift+Tab` reach every window, on screen or not: steering onto one the view
hides slides the columns along, one at a time, the way a scrolling window manager does,
until the window is in the leftmost or the rightmost column. The stack does not wrap: at
either end, the key does nothing. The mouse focuses the window under it and never moves
one.

A window opened from the one you are looking at lands in the column right after it, so it
appears beside what you were reading, and closing it while it still has the keyboard
gives the keyboard back to that window. Picking a window that is already open and on
screen leaves it where it is. Picking one the view does not show brings it to that same
spot, as a new window would open, with its scroll and size kept; closing it while it still
has the keyboard gives the keyboard back to the window it was brought from. Whatever is open stays open, and `Tab`
reaches every window. The session remembers the stack's order and where the view was, so
the next start puts them back there.

Every key that opens a window has a twin that opens it before the one you are looking at
instead: the new window takes the start of that window's column and pushes it right, and
the view slides so both stay on screen. The leader keys take the capital letter
(`<leader>G`, `<leader>C`, `<leader>T`) or `Shift+Enter` for a terminal, and wherever
`Enter` opens a window (the pickers, the panel, the git log, a todo's window),
`Shift+Enter` opens it before. In the panel, `n` starts a new conversation or item after
the focused window and `N` before it.

The window picker (`<leader>Space`) lists the open windows and, once you type, every
file of the repository by fuzzy name. It is the way to open a file and the way to get
back to anything.

### Reading code

A file opens as a read-only view with line numbers. Markdown files (`.md`, `.markdown`)
open rendered as a document instead, and `m` switches between the rendered view and the
source.

- **Search**: `/` and `?` search by regular expression, `n` and `N` move between
  matches. In a rendered file they switch to the source first.
- **Line highlights**: in the source view, `Shift`+drag marks lines and `Ctrl`+drag
  unmarks them. `:` opens the command line in either view to type the ranges
  (`highlight 12-40, 87`). The marks are saved with the session: they are the notes you
  leave while reading. They stay on their line numbers when the file changes.
- **Text marks**: in the rendered view, `Shift`+drag marks text by word, across lines
  if you drag across them, and `Ctrl`+drag unmarks it. Both kinds of mark are painted in
  both views. A mark follows its text when the file is edited. When the text is gone (an
  edit, another branch) the mark is kept as lost and placed again if the text comes
  back. The title bar lists the line ranges; in the rendered view it also counts the
  marks: `[3-5 · 2 marks, 1 lost]`.
- **Symbol highlights** (source view only): double-click a symbol and every reference to it across the
  repository takes the same color, one color per symbol, also saved. Double-click it
  again to remove it. This is how a value or a type is followed through the code.
- **Selection**: drag to select and copy, by word; triple-click takes the line in the
  source view. A rendered file copies its Markdown source.
- **Editing**: `e` opens the file in `$VISUAL` or `$EDITOR` in a terminal window.
  `<leader>:` then `!cmd` runs a command in a new terminal, with `%` standing for the file, `%dir` for
  its directory, `%crate` and `%repo` for the nearest `Cargo.toml` and `.git`, and
  `%project` for the name of the repository directory; `%%` is a literal `%`. Typing `%`
  lists the forms that expand there, filtered by the name typed after it (`_` is allowed
  in a name); Tab moves the highlight through them and Enter takes the highlighted one.

The syntax colors and the symbol references come from rust-analyzer, through an LSP
client in `src/lsp.rs`. That client is what an IDE's code intelligence runs on, and here
it serves reading only: Explorer asks for semantic tokens for coloring, hover to name
the symbol under the cursor, and references to find every use of it in the repository.
It asks for nothing else — no diagnostics, no completion, no rename — and only
rust-analyzer is wired in, so only Rust files get colors and references. Other files are
plain text. The command line's `all-features` and `features ...` tell rust-analyzer
which cargo features to analyze.

### Terminals

`<leader>Enter` opens a shell in a window like any other, with real terminal emulation, a
scrollback, and mouse selection. Keys go to the shell while the terminal is grabbed;
scrolling releases it, and a click, `Enter` or `q` grabs it again. At the next start
every terminal is reopened in its directory, and a terminal that was started for a
command runs that command again. Terminal processes survive closing the window Explorer
runs in (see Sessions), but not quitting Explorer.

### Sessions

Explorer keeps one background session per repository. The first `explorer` started in a
repository starts it and attaches to it; closing the terminal only detaches, so terminals
and running agent turns carry on. Running `explorer` again, from any terminal, takes the
session over: the terminal that had it is detached and told so. `<leader>d` detaches the
terminal you are in and leaves the session running. `<leader>s` opens the session picker:
fuzzy-filter every project you can switch to, running ones first, and Enter moves your
terminal to its session (starting it when needed) without leaving Explorer; Ctrl+X,
pressed twice, ends the highlighted running session. Paths are written relative to the
`projects` directory, with `~` for your home directory, and the same short path is shown
in the top bar and, in a session, the terminal title. Explorer started in your home
directory is only a launcher for this picker: it loads no files, starts no services or
devshell, saves no session, and exits once you pick a project or press Esc. Quitting Explorer ends the session.

- `--no-session` runs a separate instance, as Explorer did before sessions.
- `--replace` ends the running session and starts a new one with the arguments you gave.
  Without it, the arguments of a launch that attaches are ignored.
- A session started by another build of the binary refuses to be attached; end it with
  `--replace`.
- The session inherits the environment of the launch that started it (`TERM`,
  `SSH_AUTH_SOCK`, `WAYLAND_DISPLAY`, ...), whatever terminal attaches later. Under an
  environment (below), `SHELL` is set back to the launch's after the environment loads, or
  to your login shell when the launch was itself inside a devshell.
- In it, the session runs Explorer inside the repository's own environment, whichever
  terminal or picker started it: under `nix develop` when the root has a `flake.nix` and
  the repository is trusted (`:trust`), else under the `fallback-command` of `config.kdl`,
  else as it is. `:env none` turns this off for the repository, `:env <command>` runs
  Explorer under that command instead (`direnv exec .`, for one), `:env auto` goes back to
  the default, and `:env` alone shows the setting. `:restart` starts Explorer again with
  the environment loaded again, on the same terminal, and reopens the terminal panes. It
  refuses while agent turns run, which a restart would cut short, or prompts are queued,
  which it would send back to their windows' drafts, and names them; `:restart!` restarts
  anyway. Trusting a repository with a `flake.nix` does that on its own, unless an agent
  turn is running or a prompt is queued, which waits for `:restart`. Because Explorer runs
  inside that command, whatever it inherited that names a temp directory (`TMP`, `TEMP`,
  `TEMPDIR`, `TMPDIR`, `NIX_BUILD_TOP`) is cleared first: a devshell points them all at a
  scratch directory of its own. A `flake.nix` or a
  command that fails never falls through to the `fallback-command`: Explorer starts
  without any environment instead, in the same terminal, with the last lines of the error
  as a notice, and `:restart` tries again once it is fixed. This covers a switch from the
  session picker too. Start Explorer from a plain shell: a devshell it was launched from
  is not undone, so its variables (and its `CARGO_TARGET_DIR`) leak into every session it
  starts, and a notice says so.
- The session keeps its own files on the disk builds go to: in `target/explorer/` (made for
  a Rust repository that has no `target/` yet, as long as git ignores it), or in
  `<target>/explorer/<hash>/` when `CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR` or
  `build.target-dir` in a cargo config (`.cargo/config.toml`, or the older `.cargo/config`,
  of the repository or of a directory above it, then `$CARGO_HOME`'s) sends builds
  elsewhere. This is a guess made before the devshell loads, since cargo usually comes from
  it: the variables are read from the launch's environment, so one a devshell's
  `shellHook` exports does not move Explorer's directory, nor does an outer cargo
  workspace; `build.target-dir` in a cargo config is the way to move it. Feedback turns ask
  cargo itself where builds go, so a wrong guess only puts Explorer's directory on another
  disk. Its `tmp/` only holds the
  scratch directories nix leaves behind, and the session empties it when it starts:
  what Explorer starts on the host (terminals, `!` commands, rust-analyzer) uses `/tmp`,
  while a sandboxed agent turn gets a private `/tmp` under the repository's
  `target/explorer/`. A flake's devshell is kept there as a
  nix profile (`nix develop --profile .../devshell`), with GC roots for the inputs of each
  `flake.lock` under `devshell-inputs/`: a garbage collection with no session open keeps
  the toolchain and the sources needed to evaluate the flake, and a branch on an older
  `flake.lock` finds its own again. Nothing is ever pruned: `cargo clean`, or removing
  `devshell*`, frees them at the next collection; under a redirected target directory, the
  roots of a deleted repository stay until you remove its `explorer/<hash>/`.
- Anything started below Explorer (panes, agents) runs standalone.

### Git

`<leader>g` opens a log of HEAD, or of any branch or tag (`b`), with a live fuzzy filter
(`/`), branch and tag decorations and conventional-commit coloring. `Enter` opens the
diff of a commit, file by file, with the lines it adds and removes counted in the title
bar. `Space` lists the files with their counts, by fuzzy path: `Enter` jumps to one and
unfolds it. A click on a file's header toggles its fold. `Up` and `Down` step between the
files, `Shift+Up` and `Shift+Down` scroll one row, `Left` and `Right` fold and unfold a
file (`Cargo.lock`, `docs/knowledge/` and deleted files start folded; a reversed diff
folds added files instead of deleted ones, and a comparison folds neither), and `/`, `?`,
`n` and `N` search the diff. `s` shows the old lines beside the new ones, in a window two
columns wide, and `s` again goes back. Where the diff has a single column, beside the window
you moved to or in a terminal under 150 cells, it is unified until it gets both back. Either
way, a removed line and the added line it became have the words that differ marked. `<` and `>` swallow the diff window just before or after
this one: the diff then covers everything both showed, from the oldest commit to the
newest. Two commits on diverged branches are compared with each other instead, and other
diverged diffs do not join. `r` reverses a diff. `l` opens the git log at the newest
commit of the diff, and `L` opens it before the diff instead of after. Several logs can
be open at once. Status and blame are planned, to finish replacing `tig`.

### The agent

`<leader>c` opens the Conversation Tree panel, and each node of it opens in a Discussion
window: the prompt, fixed at the top; the thinking, the work log of the tool calls and the
reply rendered as Markdown, which scroll; a status line; and an input for the next prompt.
`<leader>t` opens the same panel on the todo list.

**A tree, not a line.** Agent CLIs keep a conversation as one flat session. Work does
not go in a line: it starts from a framing prompt and splits into a feature here, a bug
there, a design question that leads nowhere. In Explorer every prompt is a node, and any
node can be continued, so any node can be forked. Going back to an earlier point and
taking another direction keeps the first one. The same prompt can be replayed with
another model as a sibling, for a second opinion. Each node gets a generated title and
summary, so the tree of a repository reads like the history of how it was thought out.
A turn that stopped — a rate limit, a failure, a cancel — keeps its reasoning: sending a
message on that node resumes it where it left off, and `/continue` resumes it with
nothing to add.

**Two kinds of turn.** A prompt is a _feedback_ turn unless you say otherwise. The agent
is then a teacher: it explains, gives its opinion, disagrees when it should, and may
edit, build and run the tests to check what it claims. Whatever it changed is discarded
when the turn ends. Once the discussion has settled on something, `/commit` starts a
_commit_ turn: the agent carries out what was decided and commits it. You choose which
one a prompt is; Explorer never guesses.

**Every change is a commit, and every commit has a prompt.** The tree records the
commits each node produced, so any line of code can be traced, through `git blame`, back
to the sentence that asked for it. The commits themselves stay clean: no trailer, no
link, no mention of a tool. Since everything the agent does either ends up in git or is
thrown away, it works without permission prompts. The price is two rules: a prompt needs
a clean working tree, and two turns that work in the repository itself never run side by
side. A feedback turn works in a reflink copy of the repository when `target/` already
holds a build, and up to `parallel-copies` of those (four by default, in the `agent` block
of `config.kdl`) run side by side; a commit turn, or a feedback turn planned in place,
starts beside them, and waits only while a copy is still being made, since making one
walks the tree it would write. The copies wait for it. A message sent to the window of
the turn that is running joins that turn, at its next round, so it can steer the agent
while it works; a prompt that has to wait is queued, in order.

**A knowledge base, written by the agents.** Short entries under `docs/knowledge/`, one
file each, say what the code does and which files it lives in, so a turn reads a few
entries instead of the code. The `knowledge` tool is the way to write them: a commit turn records,
changes and removes entries, and each change is staged so the commit that carries the code
it describes takes it along, while a feedback turn reads them. An entry edited by hand is read and committed too, but only the tool keeps its layout. `/update` runs the whole
pass: the agent checks every entry against the code, fixes what went stale, and adds what
is missing, and its entries are committed as `docs(knowledge): update` when the turn ends.

**Run something when the agents are done.** `<leader>:` opens a command line over the
status bar. `!<command>` runs a command in a new terminal, and
`after-agents <command>` keeps one for later: once a turn has run and the whole queue
of every Explorer session has finished (`after-agents --here <command>` waits for this
session only), it runs in the background, with no terminal and no focus change, so it
cannot ask for input. A countdown (5 seconds by default) shows in the status bar first,
and any key press, paste or mouse event cancels it. `after-agents notify-send "agents
done"` is the typical use. While it waits on other sessions the status bar shows how
many have agents working, as `after-agents (2)`. The command is one-shot and kept in
memory only: a new `after-agents` replaces the pending one, a bare `after-agents` clears
it, and a command already running is killed when it is replaced or cleared, or when
Explorer exits. `%` placeholders work as in `!` (plus `%project`, the name of the
repository directory, which needs no file) and are filled in when you press Enter. Aliases
from the config (`alias poweroff "systemctl poweroff"`) stand for a command: what you type
after the alias is appended to it as is.

**Plain files.** The tree is a directory tree of Markdown files, kept outside the
repository in `~/.local/share/explorer/conversations/`. It can be read, searched and
backed up without Explorer, and the agent itself can consult all of it, not only the
branch it is in, to find an earlier decision and the reason behind it.

**A todo list.** Agents file what they notice but is out of scope, and read it back, with
the `todo` tool; the items are personal notes kept outside the repository in
`~/.local/share/explorer/todos/`, not issues. An item opens in a window: a header card
with the title, the dates, the id, the status, the priority and the parent (a click copies a
date, the id, the status, the priority reason or the parent id), a body and comments
shown as Markdown, sub-items, the conversations linked to it and a log of every change.
Selecting copies, as in a conversation, and `Shift`+drag highlights text,
`Ctrl`+drag removes the highlight, and `j` and `k` move a cursor from block
to block, Enter opening a sub-item or a linked conversation. `e` edits the block under the
cursor in place (the title, body or a comment; Enter saves, `Shift`+Enter adds a
line, Esc cancels), `c` adds a comment, `d` twice deletes one, `s` and `p` set the item's status and
priority, `i` investigates it, and `n` or `N` writes a new
sub-item of it, in a window after or before this one. With a summary model configured, that model writes each item's
summary, and writes it again whenever the body changes, whoever changes it; for a new item
it also writes the title.

`<leader>c` opens the Conversation Tree panel on the conversation tree and `<leader>t` on
the todo list, whatever list was shown last. Opened from a conversation or todo window, it
selects what that window shows, clearing the list's filter. While the panel is open each
of the two keys toggles its own list: the key of the list in front closes the panel, the
other one brings its list forward, leaving both lists' filter, cursor and scroll alone,
and does nothing while a filter is being typed or a status, priority or reason is being
chosen. `Tab` switches between the two (and back, with `Shift`+`Tab`): the items as a
hierarchy, by status then priority, the selected one showing its summary; `/` filters,
the closed and done ones stay listed last, `s` and `p` set the status and the priority, with an
optional reason, `n` and `N` add a top-level item, in a window after or
before the focused one (sub-items are written from their parent's window), `d` twice deletes the item with its
sub-items (never the conversations linked to them), and Enter opens the item. `i`, in
the list or in an item's window, opens a new conversation asking an agent to investigate
the item; edit the prompt or change the model first, and the conversation is linked to the
item once sent. A conversation under a linked one is told which items it works under.

**Any model.** An endpoint is an OpenAI-compatible server, an OpenCode Go, Kimi Code or Cline
subscription, an OpenRouter key, or a Claude subscription through the local `claude` CLI. The model is
picked per prompt (`<leader>m`) as `endpoint/model/effort`, and a branch can change model
on the way. The status bar shows how much of the subscription behind the focused
conversation is used, or what an OpenRouter key has spent.

Also there: custom slash commands (one Markdown file each), `/compact` to summarize a
long branch and continue from the summary, `/update` to check the knowledge base of the
repository against its code, a work log of the tools the agent called, and
highlights in prompts and replies that persist like the ones in files.

## Getting started

Requirements:

- Linux, and a terminal with mouse reporting.
- A nightly Rust toolchain. `flake.nix` provides one (`nix develop`).
- `git` on `PATH`.
- Optional: `rust-analyzer` for colors and symbol references in Rust code, and the
  `claude` CLI, logged in, for `claude-code` endpoints.

```sh
git clone https://github.com/cecton/explorer
cd explorer
cargo build --release
```

Run the binary from anywhere inside a git
repository; `--theme <name>` overrides the theme.

The leader key is `` Alt+` ``. Press it and the status bar lists every shortcut of the
window in focus; `Esc` closes it without doing anything. Five of them are enough to
begin: `<leader>Space` for the window picker (files included), `<leader>Enter` for a
terminal, `<leader>g` for the git log, `<leader>c` for the conversation tree and
`<leader>t` for the todo list.

The conversation tree panel takes the first column with no window in it. When every column
has one, it covers the column just right of the one you were in, so the window you were
working in stays in view; from the last column it covers the one on its left. A
side-by-side diff that fills the surface keeps its left half in view.

### Configuration

`~/.config/explorer/config.kdl`, all of it optional:

```kdl
theme "ayu_evolve"

keybindings {
    open-git-log "ctrl+g"
}

after-agents {
    grace-seconds 5
}

padding 1

writable "~/.cache" "~/.npm"

environment {
    fallback-command "nix develop path:/home/me/nix/generic --profile /home/me/.cache/generic-devshell --command"
}

alias poweroff "systemctl poweroff"
alias notify "notify-send %project"

agent {
    endpoint "claude" {
        kind "claude-code"
        models "opus" "sonnet"
    }
    endpoint "kimi" {
        kind "kimi-code"
        url "https://api.kimi.ai/coding/v1"
    }
    endpoint "opencode-go" {
        kind "opencode-go"
    }
    endpoint "cline" {
        kind "cline"
        url "https://api.cline.bot/api/v1"
    }
    endpoint "openrouter" {
        kind "openrouter"
    }

    summary-model "kimi/kimi-k2/low"
}
```

- `theme`: one of the bundled Helix themes. The `:theme` command picks one with a live
  preview and saves it for the repository.
- `keybindings`: rebinds a shortcut by the name of its action (`open-git-log`,
  `send-to-back`, …). The names are the slugs in `Action::from_slug` (`src/tui/keymap.rs`).
- `projects`: the directory your repositories live in (`projects "~/repos"`). The session
  picker lists the repositories below it and writes their paths relative to it, and
  `:writes projects` lets agent turns write in it (see Status).
- `writable`: directories that stay writable in every repository whose agent turns are
  limited with `:writes` (see Status).
- `after-agents`: `grace-seconds` is the time during which a key press, paste or mouse
  event cancels the command once the agents are done. The default is 5, and 0 runs it at once.
- `padding`: the space a window leaves around text you read, in rows; the sides take twice
  as many columns. It pads a conversation window (between its parts and below its input,
  with no gap above the prompt), a rendered markdown file and a report (above and at the
  sides), a git log's commit description (at the sides, with a gap above it), and a todo window (at the sides). Code, diffs, lists and terminals keep every
  column. The default is 1, and 0 fills the windows edge to edge, apart from a todo's
  cursor gutter.
- `environment`: `fallback-command` is the shell command a session runs Explorer under, in
  the repository root, when a repository has no `flake.nix` or is not trusted (see
  Sessions). It is a prefix,
  like `nix develop path:... --command` or `direnv exec .`: Explorer's own command line is
  appended to it. Explorer adds nothing to it, so give `nix develop` a `--profile` yourself
  to keep that shell across garbage collections, as in the example above.
- `alias`: each `alias <name> "<command>"` line names a command for the shell commands
  (`!` and `after-agents`): the text typed after the name is appended unquoted, so
  `after-agents notify build done` runs `notify-send 'repo' build done`. An alias shadows a
  program of the same name. `alias <name> <command>` on the command line sets an alias of
  the repository, saved with its session, which wins over the config's; `alias <name>`
  removes it.
- `agent`: the endpoints, and the model that writes the titles and summaries of the
  tree. Without `summary-model` a node is titled by the first line of its prompt. An
  `openrouter` endpoint states what its API key has spent and the limit it enforces in
  the status bar, or what is left of the account's credit when the key has no limit. An
  endpoint name is declared once: a second `endpoint` of the same name fails the config at
  startup, naming it, and so does a second `agent` block.

Tokens stay out of the configuration, in `~/.local/share/explorer/auth.kdl`, one line
per endpoint name. A `claude-code` endpoint needs none.

```kdl
kimi "sk-..."
opencode-go "sk-..."
```

### Custom slash commands

A command is a Markdown file in `~/.config/explorer/commands/`, named after the command.
Typing `/name something` sends the file's prompt with `something` appended, so the file
can end mid-sentence. This is the `squash.md` in use here:

```markdown
---
system-prompt: off
argument: commit-like
description: Squash commits since a given ref into one with a new detailed message
---

Squash all commits into a single commit since <ref>. Discard the existing commit
messages. Generate a new detailed, structured commit message that summarizes all
changes made in the squashed commits. Use `git reset --soft <ref>` and `git commit` to
accomplish this. Squash all commits since:
```

`/squash HEAD~3` then reads as one instruction. The two metadata fields are what the
input hints at while the draft is only the command name: `<commit-like>` and the
description, so the command documents itself where it is used.

`system-prompt: off` is what makes this one work. The turn gets no mode prompt and no
feedback note, and it closes like a commit turn instead of being reset, so the
`git reset --soft` it runs sticks and the squashed commit is recorded to the node. The
flag is stored with the node, so replaying it later behaves the same. A command without
it is an ordinary feedback turn: the agent may try things, and they are discarded.

## Status

Explorer is used every day by its owner and by nobody else. Know this before trying it:

- The agent runs every tool call without asking, the shell included. What protects you
  is git. A feedback turn in a repository that has a build works in a reflink copy of it,
  mounted at the repository's own path: the agent's writes land in the copy, which is
  deleted when the turn ends. That is a guard against accidents, not a sandbox: the agent
  still reaches the rest of the host. Where `target/` exists and git ignores
  `target/explorer/`, every feedback and commit turn also gets its own `/tmp`, kept under it
  and deleted with the turn, so files an agent writes to `/tmp` stay out of the host's
  `/tmp`, whether or not the turn works in a copy.
- For a repository where a mistake elsewhere would be costly, `:writes` limits where agent
  turns can write. The setting is saved with the repository's session and applies from the
  next turn; `:writes` alone shows it.
  - `:writes anywhere` is the default: no limit.
  - `:writes repository [dir...]` leaves writable only the repository, the directories you
    list and the `writable` ones of `config.kdl`.
  - `:writes projects [dir...]` also leaves the `projects` directory of `config.kdl`
    writable. It follows the configuration, after a `:restart`, while a directory you list
    stays the one you typed.

  Listed directories must exist, be absolute or start with `~`, and hold no space. The
  directories of `writable` in `config.kdl` are added to every limit, after a `:restart`;
  they may hold spaces and must otherwise pass the same checks. Under a
  limit a turn can also write `/tmp`, `~/.claude`, `~/.cargo/registry` and `~/.cargo/git`,
  the git directory of a linked worktree, and the files Explorer keeps for the turn. The
  rest of the host is read-only, so list what else your builds write: `/nix` for `nix`, or
  a target directory outside the repository. A turn is refused when a directory is missing
  or the sandbox does not work on this host.

  This guards against mistakes; it is not a security boundary. The agent still reads your
  files and uses the network, it can ask a program outside the sandbox to write for it
  (`systemd-run --user`), and the MCP servers and terminals Explorer itself runs are not
  limited.
- Code intelligence is Rust only.
- There is no file tree: files are opened by name.
- Not built yet: git status and blame panes, an export of the tree into the repository,
  and a tool for the agent to walk the architecture of a codebase without reading all of
  it.

## Further reading

- [`AGENTS.md`](AGENTS.md): the map of the source code, the build commands and the rules
  for working on it.
- [`prompts/`](prompts): the system prompts of the two modes.

## License

Explorer is licensed under the GNU General Public License, version 3 or (at your option)
any later version ([LICENSE](LICENSE) or <https://www.gnu.org/licenses/gpl-3.0.html>).

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work shall be licensed under the same terms, without any additional
terms or conditions.

Two things hold other people's work: the TUI framework, `r3bl_tui`, pulled as a git
dependency and Apache-2.0, and `themes/`, copied from Helix, where each theme keeps its own
license and names it in its header when it has one.
