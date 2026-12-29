# DevDeck

<img src="https://raw.githubusercontent.com/LBF-Tools/DevDeck/main/assets/devdeck.png" width="96" alt="DevDeck icon" align="right">

A native, ultra-light Git client and code workbench for Windows, modeled on VS Code.

It started as VS Code's **Source Control** view in a window of its own. Today it also has a file explorer, a text editor,
search and replace in files, split editor groups, file history, an integrated terminal, and one-click sessions of
Claude Code, Codex and Cursor Agent. It is still a single 2.7 MB `.exe`, built to run in many windows at the same time
with almost no memory or CPU cost.

- **Stack:** Rust, raw Win32 and GDI. `windows-sys` is the only dependency: no runtime, no web view, no GPU context, no
  garbage collector.
- **Git:** runs your own `git.exe`, so your git config, hooks and Git Credential Manager apply.

**Contents:** [Install](#install) · [Command line](#command-line) · [Features](#features) · [Keyboard](#keyboard) ·
[Settings](#settings) · [Footprint](#footprint) · [Development](#development)

## Install

Requires 64-bit Windows 10 1809 or later (the integrated terminal needs it) and `git` on `PATH`.

1. Download the zip of the [latest release](https://github.com/LBF-Tools/DevDeck/releases/latest) and extract it where you
   want to keep it. The current build of `main` is in
   [`devdeck-win-64`](https://github.com/LBF-Tools/DevDeck/tree/main/devdeck-win-64).
2. Optionally run `install.bat`. It adds the folder to your user `PATH` and *Open with DevDeck* to the Explorer menu of
   folders, folder backgrounds, drives and files (on Windows 11 under *Show more options*). `uninstall.bat` undoes both.
3. Start `devdeck.exe`, or run `devdeck .` in any folder.

There is nothing else to install: the C runtime is linked in. To build it yourself, see [Development](#development).

## Command line

```
devdeck.exe [options] [paths...]

  .                  the current folder
  C:\repo            a folder: a repository, a folder inside one, or one without Git
  C:\repo\.git       the .git folder opens its working tree
  C:\repo\a.txt      a file opens its repository and shows that file's changes
  C:\r1 C:\r2        each extra path opens in its own window

  -h, --help                  print usage
  -v, --version               print the DevDeck and git versions
  -n, --new-window            open an empty window instead of the last folder
      --history               show the Git history of the given files instead of their changes
      --install-context-menu  add "Open with DevDeck" to the Explorer menu (current user)
      --uninstall-context-menu  remove it
```

Without a path, DevDeck opens the last folder. `file:///` URLs work as paths too.

## Features

### Source control

- **Changes:** Merge, Staged and Changes groups as a list or a folder tree, with multi-select and stage, unstage and
  discard for files, folders and groups. Untracked files can have a group of their own. Conflicts show their kind (Both
  Modified, Deleted By Us...).
- **Commit box:** commit, amend, commit all, signed off, no verify, empty, Commit & Push and Commit & Sync. The button
  turns into *Sync Changes*, *Publish Branch* or *Continue* when that is the next step. `↑` / `↓` bring back the last 50
  messages of the repository, and merge and rebase messages are prefilled.
- **Optional helpers** (Command Palette): auto fetch every 3 minutes, a warning for long commit messages, and a question
  before committing to `main` or `master`.
- **Several repositories:** the opened folder stays open while Source Control works on one of its repositories, found in
  its parent folders and up to 3 levels down. The *Repositories* section shows each one's branch, change count and
  incoming / outgoing commits, and a click switches to it.
- **Graph:** the commit graph with branch and tag badges, incoming / outgoing changes, a branch filter, and search by
  message, author or commit ID. The context menu has checkout, branch, tag, cherry-pick, revert, merge and compare.
- **Branches:** local branches with their upstream and ahead / behind counts, remote branches and tags. Check out, create,
  rename, merge, rebase, push, pull, set the upstream and delete, also for several at once. One button deletes all
  local branches whose remote branch is gone.
- **Compare** any branch, tag or commit with the current branch, the working tree or another ref.
- **And:** fetch, pull (rebase), push (force with lease), stash (untracked, staged only, apply, pop, drop, view), tags,
  remotes, clone, init, abort / continue, undo last commit, and an Output panel that logs every git command.

### Diffs and merge conflicts

- Side-by-side or inline, whole file or collapsed to the changes, with the changed words highlighted and change marks on
  the scroll bar. Whitespace changes can be hidden and long lines wrapped.
- Stage, unstage or revert a block, or just the lines you select.
- Files with merge conflicts show *Accept Current*, *Incoming* or *Both* on each conflict, *Accept All* for one side, and
  *Mark Resolved*.

### File History

`Shift+Alt+H`, the clock button of a file or diff, or *File History* in the right-click menu of a file.

- The commits that changed a file, newest first, above the diff of the selected one. Uncommitted changes are the first
  row, and the list follows the file across renames.
- Compare any two versions (`Ctrl+click` a second commit), or one with the working tree.
- Search by message, author, commit ID, branch or tag, or find the commits that added or removed a text.
- Open the whole commit, view the file as it was, restore that version, or open the commit on GitHub, GitLab, Bitbucket or
  Azure DevOps.

### Explorer and editor

- **Explorer:** the folder tree with git status colors and dimmed ignored files. Create, rename, delete (to the Recycle
  Bin), cut, copy, paste and drag files and folders, with multi-select. Folders without a repository open too.
- **Editor:** undo / redo, auto-indent, line and comment commands, matching brackets, word wrap, overtype and quick diff
  marks next to the line numbers with *Stage Change* and *Revert Change*. There is no syntax highlighting.
- **Files are kept as they are:** encoding and line endings are preserved, and can be changed from the status bar. Closing
  a modified file asks first, and saving asks before overwriting changes made outside DevDeck. Binary files and files over
  16 MB aren't opened; files that aren't valid UTF-8 or UTF-16 are read-only.
- **Tabs and groups:** preview, pinned and reopenable tabs in the title bar, most recently used switching with
  `Ctrl+Tab`, and split editor groups side by side: drag a tab to an edge, or press `Ctrl+\`.
- **Links:** `Ctrl+click` a URL or a file path (also `path:line:col`) in the editor, diffs, the terminal or the output. It
  never runs a program or a script, and network paths aren't links.

### Find and go to

- **Go to File** (`Ctrl+P`): fuzzy file search with recently opened files first. `name:120` opens the file at a line, and
  `>` switches to the Command Palette.
- **Find and Replace** in a file, and **Search** and **Replace in Files** with include / exclude globs, results as a list or
  a tree, and replacing per match, file or folder. Unsaved changes are searched too.
- Both have match case, whole word, regular expressions and preserve case. Regular expressions use JavaScript syntax
  without backreferences, lookaround and `\p{...}`, and run in linear time.

### Terminal

- A ConPTY terminal with true color, mouse support for full-screen apps, hyperlinks, 3,000 lines of scrollback and find.
- PowerShell 7, Windows PowerShell, Command Prompt, Git Bash and WSL are detected.
- Several terminals at once, in the panel or as editor tabs, and they move between the two while running. The panel can
  be maximized to full width, full height or full screen.
- New terminals get the current environment variables, so a changed `PATH` needs no restart of DevDeck. Pasting several
  lines asks first when the shell has no bracketed paste.

### Coding agents

The activity bar has a button for each agent. It starts a new session in an editor tab, in the open folder.

| Agent | New session | Install command |
|---|---|---|
| Claude Code | `Ctrl+Shift+A` | `winget install -e --id Anthropic.ClaudeCode` |
| Codex | `Ctrl+Shift+O` | `winget install -e --id OpenAI.Codex` |
| Cursor Agent | `Ctrl+Shift+U` | `irm 'https://cursor.com/install?win32=true' \| iex` (PowerShell) |

When an agent isn't installed, DevDeck offers to run the install command for you. The *Open* command of each agent in the
Command Palette goes back to the session that is already running.

### Window

- Command Palette (`Ctrl+Shift+P`) with every command and its shortcut.
- Dark and light themes, zoom, per-monitor DPI, and a side bar that sits on either side or hides.
- *Go Back* / *Go Forward* through the places you visited, also with the mouse's back and forward buttons.

## Keyboard

### General

| Key | Action |
|---|---|
| `Ctrl+Shift+P` / `F1` | Command Palette |
| `Ctrl+P` / `Ctrl+E` | Go to file (`Ctrl+P` again selects the next one, releasing `Ctrl` opens it) |
| `Ctrl+G` | Go to line / column |
| `Ctrl+Shift+E` / `Ctrl+Shift+G` | Show the Explorer / Source Control, with the keyboard in the commit box |
| `Ctrl+Shift+F` / `Ctrl+Shift+H` | Search / replace in files |
| `Ctrl+O` / `Ctrl+R` / `Ctrl+Shift+N` | Open folder / open recent / new window |
| `Ctrl+B` / `Ctrl+J` | Toggle the side bar / the output |
| `Tab` / `Shift+Tab`, `F6` / `Shift+F6` | Next / previous view, next / previous part of the window |
| `Alt+←` / `Alt+→` | Go back / forward |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0`, `Ctrl+wheel` | Zoom in / out / reset |
| `F5` | Refresh, and look for repositories again |
| `Shift+F10` / Menu key | Context menu |

### Tabs and editor groups

| Key | Action |
|---|---|
| `Ctrl+W` / `Ctrl+F4`, `Ctrl+Shift+W` | Close the tab, close all tabs (pinned tabs stay) |
| `Ctrl+Shift+T` | Reopen the last closed tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Switch tabs in most recently used order |
| `Ctrl+PageDown` / `Ctrl+PageUp` | Next / previous tab (in the panel: terminal) |
| `Ctrl+\` | Split the editor |
| `Ctrl+Alt+←` / `Ctrl+Alt+→` | Move the tab to the left / right group |
| `Ctrl+1` ... `Ctrl+4` | Focus the first ... fourth group |
| `Alt+Shift+R` | Reveal the active file in the Explorer |

### Source control and diffs

| Key | Action |
|---|---|
| `Ctrl+Enter` / `Ctrl+Shift+Enter` | Commit / commit all |
| `↑` / `↓` (at the start / end of the commit box) | Previous / next commit message |
| `Enter`, `Del` (Changes) | Open the changes, discard |
| `Enter`, `F2`, `Del` (Branches) | Check out, rename, delete |
| `F7` / `Shift+F7` | Next / previous change or conflict |
| `S` / `U` (diff) | Stage / unstage the selected lines |
| `Backspace` (diff) | Back to the commit |
| `Shift+Alt+H` | File History |
| `↑` / `↓`, with `Shift` (File History) | Select a commit, compare two |
| `Enter`, `Ctrl+F` or `/`, `Ctrl+C`, `Esc` (File History) | Open the commit, search, copy its ID, end the comparison or search |

### Lists

| Key | Action |
|---|---|
| `↑` `↓` `PageUp` `PageDown` `Home` `End` | Move |
| `←` / `→` | Collapse / expand, or go to the parent |
| Letters | Go to the next row whose name starts with them |
| `Ctrl+click`, `Shift+click`, `Shift+↑` / `Shift+↓`, `Ctrl+A`, `Esc` | Select several, select all, back to one |
| `F2`, `Del` / `Shift+Del` (Explorer) | Rename, delete to the Recycle Bin / permanently |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V` (Explorer) | Cut / copy / paste files and folders |
| `Shift+Alt+F` (Explorer) | Find in folder |

### Editor and find

| Key | Action |
|---|---|
| `Ctrl+S` | Save |
| `Ctrl+Z` / `Ctrl+Y` or `Ctrl+Shift+Z`, `Ctrl+U` | Undo / redo, cursor undo |
| `Alt+↑` / `Alt+↓`, `Shift+Alt+↑` / `Shift+Alt+↓` | Move, copy lines |
| `Ctrl+Shift+K`, `Ctrl+L` | Delete line, select line |
| `Ctrl+Enter` / `Ctrl+Shift+Enter` | Insert a line below / above |
| `Ctrl+/`, `Shift+Alt+A` | Toggle line comment, block comment |
| `Tab` / `Shift+Tab`, `Ctrl+]` / `Ctrl+[` | Indent / outdent |
| `Ctrl+Shift+\` | Go to the matching bracket |
| `Alt+F5` / `Shift+Alt+F5` | Next / previous change against the index |
| `Alt+Z`, `Insert` | Toggle word wrap, overtype |
| `Ctrl+F` / `Ctrl+H` | Find / replace |
| `F3` / `Shift+F3`, `Ctrl+F3` / `Ctrl+Shift+F3` | Next / previous match, of the selection |
| `Alt+C` / `Alt+W` / `Alt+R` / `Alt+L` / `Alt+P` | Match case, whole word, regular expression, find in selection, preserve case |
| `Ctrl+Shift+1`, `Ctrl+Alt+Enter` | Replace, replace all |

### Terminal

| Key | Action |
|---|---|
| ``Ctrl+` `` | Toggle the terminal panel |
| ``Ctrl+Shift+` `` | Toggle a terminal in the editor area |
| ``Ctrl+Alt+` `` | New terminal |
| `Ctrl+Shift+A` / `Ctrl+Shift+O` / `Ctrl+Shift+U` | New Claude Code / Codex / Cursor Agent session |
| `Ctrl+Shift+M` | Maximize the panel |
| `Ctrl+C` / `Ctrl+V` | Copy the selection (without one: interrupt) / paste |
| `Ctrl+F` | Find |
| `Shift+PageUp` / `Shift+PageDown`, `Ctrl+Home` / `Ctrl+End` | Scroll by a page, to the top / bottom |
| `Ctrl+Shift+C` | Open an external terminal |

## Settings

There is no settings page: toggle options from the Command Palette, the "..." menu and the context menus. They are stored
in `%APPDATA%\DevDeck\settings.ini`, next to the recently opened files (`history`) and the commit messages (`commits`).

## Footprint

Version 0.31.0 on Windows 11, one window, with a clone of this repository open:

| | |
|---|---|
| On disk | 2.7 MB, one `.exe` |
| Processes | 1 (plus the shells of open terminals) |
| Private memory / working set | 2.7 MB / 15 MB |
| With a terminal open | 3.3 MB / 19 MB, without the shell |
| With 5,000 changed files and 300 commits | 3.7 MB / 16 MB |
| CPU time while idle for 10 s | 0 ms, in all three cases |

How it stays light:

- File changes come from `ReadDirectoryChangesW` on a thread that sleeps in the kernel. Nothing polls, and a burst of
  changes becomes one `git status`.
- `GIT_OPTIONAL_LOCKS=0` keeps a refresh from writing `.git/index`, so windows on the same repository don't get in each
  other's way.
- Only visible rows are painted, into one back buffer that is released while the window is minimized.
- Git runs on background threads, so the window never waits for it.
- A shell starts only when you open a terminal, or when the terminal was open the last time.

## Development

Requires Rust (MSVC toolchain) and `git` on `PATH`.

```
cargo build --release                         # target\release\devdeck.exe
cargo test                                    # unit tests, and integration tests on temporary repositories
cargo build --release --features guard-alloc  # debugging: out-of-bounds reads fault at once
```

[CI](https://github.com/LBF-Tools/DevDeck/blob/main/.github/workflows/ci.yml) runs the tests and the builds on every pull
request. After a change, copy `target\release\devdeck.exe` (and `README.md` / `LICENSE` when they changed) to
`devdeck-win-64`. What changed in each version is in the
[changelog](https://github.com/LBF-Tools/DevDeck/blob/main/CHANGELOG.md).

### Source layout

| Files in `src` | |
|---|---|
| `main.rs`, `app.rs`, `ui.rs` | Window and message loop; state, background jobs and git commands; layout, painting and input |
| `win.rs`, `theme.rs`, `settings.rs`, `cli.rs`, `env.rs` | Win32 / GDI helpers, colors, settings file, command line, environment of new terminals |
| `git.rs`, `watch.rs`, `repos.rs` | Git process runner and parsers, file watcher, repositories of the open folder |
| `scm.rs`, `branches.rs`, `graph.rs`, `history.rs`, `filehist.rs` | Commit box extras, Branches, graph lanes, graph search / filter / compare, File History |
| `diff.rs`, `diffui.rs`, `quickdiff.rs` | Diff parser and line patches, diff viewer extras, change marks in the editor |
| `tabs.rs`, `groups.rs`, `nav.rs` | Editor tabs, editor groups, back / forward, zoom and focus order |
| `explorer.rs`, `editor.rs`, `editlines.rs`, `wrap.rs`, `textbox.rs`, `link.rs` | Explorer, text editor, line commands, word wrap, text boxes, links |
| `find.rs`, `search.rs`, `glob.rs`, `quickopen.rs`, `fuzzy.rs` | Find widget and regex engine, Search view, globs, Go to File, fuzzy matcher |
| `term.rs`, `term_ui.rs`, `term_find.rs` | ConPTY and terminal emulator, terminal views, find in the terminal |
| `tests.rs`, `guardalloc.rs` | Integration tests, guard page allocator |

`build.rs` embeds the manifest, icon and version information without a resource compiler, and `assets/make_icon.py` draws the
icon.

## License

[MIT](LICENSE)
