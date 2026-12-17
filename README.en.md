# SagamiCode

[日本語](README.md) | **English**

<p align="center">
  <!-- TODO: place a screenshot at img/screenshot.png -->
  <img src="img/screenshot.png" width="80%" alt="SagamiCode" />
</p>

<p align="center">
  <a href="https://github.com/sagami121/SagamiCode/releases/latest" style="text-decoration: none;">
    <img src="https://img.shields.io/github/release/sagami121/SagamiCode.svg?style=for-the-badge&logo=github" alt="Release" />
  </a>
  <a href="https://github.com/sagami121/SagamiCode/releases/latest" style="text-decoration: none;">
    <img src="https://img.shields.io/github/downloads/sagami121/SagamiCode/latest/total.svg?style=for-the-badge&logo=github" alt="Downloads (Latest)" />
  </a>
  <a href="https://github.com/sagami121/SagamiCode/releases" style="text-decoration: none;">
    <img src="https://img.shields.io/github/downloads/sagami121/SagamiCode/total.svg?style=for-the-badge&logo=github" alt="Downloads (Total)" />
  </a>
</p>

A notepad and lightweight code editor with git integration. Built with Rust + GPUI, with a fully hand-rolled UI.

- Looks like Windows 11 Notepad (menu bar and title bar on top, tab bar below)
- Git operations through a VS Code-style Source Control panel (left panel)
- Dark and light themes
- UI in 4 languages: Japanese, English, Simplified Chinese, and Korean. Follows the system language by default, and can be switched instantly from Settings or the command palette
- A "lightweight code editor you can open like a notepad", with syntax highlighting, a minimap, diff tabs, a command palette, a file explorer, and a terminal
- GitHub integration (login, avatar display, pull/push authentication, Gist sharing, Issue/PR list)
- Update checks (checks GitHub Releases on startup and periodically; an update button appears in the top bar when a new version is available. On Windows it downloads the MSI and updates in place, then shows the Changelog in a tab after restarting)

## Table of Contents

- [Download](#download)
- [Layout](#layout)
- [Features](#features)
- [Git Integration (Source Control Panel)](#git-integration-source-control-panel)
- [GitHub Integration](#github-integration)
- [Keyboard Shortcuts](#keyboard-shortcuts)
- [Settings and Data Locations](#settings-and-data-locations)
- [Development](#development)
- [License](#license)

## Download

Download from [GitHub Releases](https://github.com/sagami121/SagamiCode/releases/latest).

- **MSI installer** (recommended): run `SagamiCode-X.Y.Z-Windows-Setup.msi` to install to `C:\Program Files\SagamiCode` and create a Start menu shortcut. Installing a newer version automatically replaces the old one
- **zip**: extract `SagamiCode-vX.Y.Z-windows-x64.zip` and run `sagami-code.exe`. No installation needed

- Supported OS: Windows 10 / 11 (64-bit). Linux and macOS can be built from source (see "Development" below)
- Git features require git ([Git for Windows](https://gitforwindows.org/) on Windows). Without it, the app still works as a notepad
- A setup wizard (language, theme, GitHub login, etc.) appears on first launch

## Layout

| Area | Contents |
|---|---|
| **Menu bar** (top, integrated with the title bar) | App mark at the far left, then **File**: New / New Project / Open / Save / Save As / Recent Files / Exit<br>**Edit**: Undo / Redo / Cut / Copy / Paste / Delete / Select All / Find / Replace / Line Operations<br>**View**: Line Numbers / Word Wrap / Syntax Highlighting / Minimap / Animations / Zoom (in, out, reset) / Dark-Light Toggle / Folder / Source Control / History / Terminal / Settings<br>Alt+F / E / V also open the menus. Drag empty areas to move the window, double-click to maximize<br>The GitHub account is shown on the right (avatar and username when logged in, a login button otherwise). Clicking opens a menu for Gist sharing, the Issue/PR list, Settings, and logout |
| **Switches** (right side of the menu bar) | Markdown view mode icon (for `.md` files), pill-style segment switch for "Folder" (file explorer) / "Source Control" (with a change-count badge) / "History" (file history), terminal button, settings (gear) button, and minimize / maximize / close. Folder and Source Control share the left panel exclusively; History appears in a panel on the right |
| **Tab bar** (bottom) | Tabs (file name, unsaved dot, ×) and a new-tab "+". Tabs can be reordered by dragging (dragging only reorders; it does not open the file). The active tab visually connects to the editor area |
| **Left panel** | File explorer or Source Control. Drag the right edge to resize; double-click to reset to the default width. The History panel can be resized by dragging its left edge |
| **Bottom panel** | Terminal (toggle with Ctrl+`). Drag the top edge to resize |
| **Status bar** | Left: status message (normally the app name "SagamiCode". When the open file is in a git repository, shows the git branch with ahead/behind counts; click to open the branch switch/create dialog)<br>Right: line/column, character count, zoom level, line ending, encoding. Also indicates when long-line display is limited |

Buttons have tooltips (with shortcuts), and panels, menus, and dialogs use Fluent-style animations (can be turned off in Settings). Scrollbars appear in the editor (vertical and horizontal), preview, panels, settings, and diff views; the thin thumb grows on hover or drag.

## Features

### Basic Editing

- **Text editing**
  - Multi-line editing, selection (Shift+arrows / mouse drag / double-click word selection), copy/cut/paste, Undo/Redo
  - IME input support (underline during composition, blinking caret)
  - Editor fonts: Consolas for half-width characters and Meiryo for full-width (both standard on Windows). On other platforms it falls back to a monospace font and a Japanese font, with additional fallbacks for Chinese and Korean
  - The text buffer is a rope (chunked buffer) inspired by Zed. Even for 100,000-line files or single-line JSON with very long lines, rendering and highlighting are limited to the visible range, so memory and CPU usage stay low
- **Tabs**
  - Open multiple files (Ctrl+N / Ctrl+T for new, Ctrl+W to close, Ctrl+Tab to switch)
  - Drag to reorder; the order is preserved in session restore
- **File operations**: Open / Save / Save As (with a filtered dialog on Windows), drag & drop, command-line arguments
- **Encoding and line endings**
  - Automatic encoding detection (UTF-8 / Shift_JIS, etc.). The save encoding can be chosen in Settings. Saves that would lose characters during conversion are refused. Binary and UTF-16 files are not opened, to avoid corrupting their contents
  - Line endings (LF / CRLF) and the UTF-8 BOM are preserved as-is
- **Find and replace**: Ctrl+F / Ctrl+H. A floating find bar at the top of the editor scrolls to matches as you type, showing the count (current/total) and highlighting all matches. Next/previous (Enter / Shift+Enter / F3), replace all, match case / whole word / regular expressions (with `$1` expansion), IME input supported
- **Zoom**: Ctrl++ / Ctrl+- / Ctrl+0, linked to the font size
- **Auto-save**: can be enabled and its interval set in Settings
- **Recent files**: up to 10 files, accessible from the File menu
- **Background processing**: file loading and git information retrieval run in the background, so the UI never stalls on large files (loading is indicated on the tab)
- **Word wrap**: when enabled in Settings (on by default), long lines wrap at the editor width. Up/Down keys move by visual line, and line numbers are shown only on the first visual line of each wrapped line. When off, lines scroll horizontally. Diff tabs always scroll horizontally

### Startup and Restore

- **First-run setup**: on first launch (when no settings file exists), a step-by-step setup wizard appears (language → theme/font size → word wrap/minimap/line numbers → GitHub login → file associations (Windows only) → done). Each step can be skipped, and once closed it never appears automatically again. It can be reopened anytime from "Show setup again" in Settings. It is not shown when existing settings are present

- **Session restore** (on by default; can be turned off in Settings)
  - Restores the tabs open at exit on the next launch: files, unsaved untitled memos, unsaved changes, cursor/scroll positions, and the active tab
  - A file given as a command-line argument takes priority
  - When session restore is off, the traditional crash recovery is used instead (unsaved memos are stashed and restoration is offered at startup)
- **External change detection**: when an open file is changed by another app or `git pull`:
  - Unmodified tab: automatically reloaded (cursor and scroll position preserved)
  - Tab with unsaved changes: a dialog offers "Reload" or "Keep my changes"
  - Deleted file: a notification is shown (saving recreates the file)

### Projects and Navigation

- **New Project** (File menu / command palette / explorer header button / button in the panel when no root is set)
  - Choose a name, location (parent folder), and template. Templates: "Empty folder", "Rust (Cargo.toml + src/main.rs + README + .gitignore)", "Git repository (git init + README + .gitignore)", and "Rust + Git"
  - After creation, the explorer root is set to the new folder, the README opens, and Source Control recognizes the repository
  - If a non-empty folder with the same name already exists, it warns instead of overwriting (an empty folder is fine)
- **Command palette** (Ctrl+Shift+P): fuzzy-search and run every feature. Recently used commands appear first
- **File search** (Ctrl+P): recursively scans under the explorer root (excluding .gitignore entries) and fuzzy-searches file names. Enter opens the file
- **File explorer** (Ctrl+Shift+E, the "Folder" tab)
  - Shows a tree starting from the saved root, or otherwise the current file's repository root (or the file's folder if outside a repository)
  - Folders load lazily on expansion, so large folders stay responsive
  - Click to open. The current file is highlighted, `.git` is excluded, binary files are dimmed, and `.gitignore` entries are grayed out in both text and icon
  - Right-click for new file/folder, rename, delete (with confirmation), reveal in Explorer, and change root
  - Header icons: new file, new folder, refresh, collapse all (reset expansion and selection), new project, open another folder
  - Visibility, root, and panel width are restored on the next launch
- **Minimap** (toggle in Settings; on by default)
  - A scaled-down view of the whole file at the right edge of the editor, drawn with real text in a tiny font using syntax highlighting colors
  - Shows the viewport frame plus git change and search hit markers
  - Click or drag to scroll. Stays fast even for 100,000-line files through downsampling
  - Hidden in diff tabs and Markdown preview
- **Indent guides** (toggle in Settings, the View menu, or the command palette; on by default)
  - VS Code-style vertical lines for each indent level. 2 spaces / 4 spaces / tabs are detected automatically, and lines continue through blank lines
  - The guide for the block containing the cursor line is drawn slightly darker

### Editing Assistance

- **Line operations** (each is a single Undo step)

  | Operation | Shortcut |
  |---|---|
  | Duplicate line | Ctrl+Shift+D |
  | Move line | Alt+↑ / Alt+↓ |
  | Toggle comment (symbol chosen by extension) | Ctrl+/ |
  | Delete line | Ctrl+Shift+K |
  | Insert line below / above | Ctrl+Enter / Ctrl+Shift+Enter |

- **Syntax highlighting** (toggle in Settings)
  - Language is detected by extension; keywords, strings, comments, numbers, type/function names, keys, etc. are color-coded (dark/light themes, multi-line comments and strings supported)
  - 16 languages: Rust / TOML / JSON / Markdown / Python / JavaScript & TypeScript / C & C++ / HTML / CSS / YAML / Shell / PowerShell / Batch / Lua
  - The tokenizer is the generic crate `sagamicode-syntax`
- **Split editor** (two panes, left and right)
  - Open via tab right-click "Open in split to the right", Ctrl+\ (the ¥ key on Japanese layouts), the View menu, or "Split editor right" in the command palette. Each pane has independent tabs, cursor, scroll, and selection; click or Ctrl+1 / Ctrl+2 switches focus. Find, IME, saving, etc. act on the focused pane
  - When the same file is open in both panes, edits and unsaved state stay in sync (cursor and scroll remain independent). Diff and image tabs can also open in the right pane. Markdown split preview (edit + preview) works independently inside a pane
  - Drag the divider to resize panes (double-click for half width). Tabs can be moved to the other pane or the split closed from the tab context menu or command palette. Split state is not part of session restore; after restart all tabs open in the left pane (tabs themselves are not lost)
- **Markdown preview**
  - `.md` files support edit / split (side by side) / preview modes. Switch with Ctrl+Shift+V (edit → split → preview), the View menu, or the icon at the right of the menu bar
  - Supported syntax: headings, bold/italic/strikethrough, inline code, links (click to open in the browser, or open a relative `.md` path), images (local relative paths / https URLs), raw HTML common in READMEs (`<p align="center">`, `<img width="60%">`, shields.io badges, `<b>` / `<kbd>`, etc.), lists, checklists, blockquotes, GitHub alerts (`> [!NOTE]`, etc.), code blocks, tables, horizontal rules
  - Edits are reflected in real time
- **Image preview**
  - Opening an image file (PNG / JPEG / GIF / WebP / BMP / SVG / ICO) shows it in a read-only preview tab, from the explorer, drag & drop, command-line arguments (file association launch), file search, or recent files
  - Zoom via fit / 100% / zoom buttons, mouse wheel (centered on the cursor), or Ctrl++/−/0. Pan by dragging or with arrow keys; double-click toggles fit ⇔ 100%. Dimensions, file size, and format are shown in the toolbar and status bar, and transparency is shown as a checkerboard
  - Only images whose extension matches their magic bytes are opened (mismatched files and other binaries are refused as before). SVGs are rasterized at high resolution so they stay sharp when zoomed; animated GIFs show the first frame
  - Large images load in the background and are downscaled for display (up to 64 MB / 80 megapixels). External changes reload automatically, and image tabs are included in session restore (path only)

### Terminal

The **terminal panel** opens with Ctrl+`, the View menu, the terminal icon at the right of the menu bar, or the command palette.

- **Shell**
  - Multiple shell tabs in the bottom panel ("+" to add, "×" on a tab to close)
  - On Windows, pwsh is used if available, otherwise Windows PowerShell (selectable in Settings: pwsh / Windows PowerShell / cmd). On Unix, `$SHELL` is used
  - The working directory is the explorer root, or otherwise the current file's folder, or otherwise the home directory
- **Display**: 16-color / 256-color / truecolor, bold/underline/reverse attributes, and the alternate screen (vim, etc.)
- **Scrolling**: scrollback via wheel or scrollbar (typing returns to the bottom)
- **Copy & paste**: select by dragging, copy with Ctrl+Shift+C. Paste with Ctrl+Shift+V or right-click (bracketed paste supported)
- **IME input** supported
- **Resizing**: drag the panel's top edge (saved in settings; double-click resets to the default height)
- **Process exit**: shows the exit code; press Enter or the button to restart. Child processes are reliably terminated when the app exits
- **Heavy output**: per-frame processing is capped, so massive output does not stall the UI
- The PTY (ConPTY on Windows, openpty on Unix) and ANSI/VT emulation are handled by the generic crate `sagamicode-terminal`

### Appearance and Settings

- **Animations** (toggle in Settings; on by default): smooth Windows 11 / Fluent-style motion
  - Panel open/close sliding
  - Menu, dialog, and command palette fades
  - Segment indicator and toggle knob movement
  - Button hover fades, etc.
- **Settings** (changed in the Settings screen, applied and saved immediately): language (follow system / 日本語 / English / 简体中文 / 한국어, switched instantly), dark/light, font size, line numbers, word wrap, syntax highlighting, minimap, indent guides, animations, session restore, auto-save (on/off and interval), save encoding, git auto-commit, terminal shell, file associations (Windows only), GitHub login, and re-running setup. Panel visibility/width and terminal height are also restored on the next launch
- **File associations** (Windows only, toggle in Settings; off by default): when on, SagamiCode is added as an "Open with" candidate for text extensions (.txt / .md / .rs / .toml / .json, etc.), and double-clicking opens the file (passed as a command-line argument). The default app is never changed forcibly; to make it the default, use the button in Settings to open Windows' "Default apps" screen. Turning it off removes the registration (other apps' candidates and defaults are untouched). If the exe is moved, it re-registers at the new location on the next launch
- **Multilingual UI**
  - Menus, settings, panels, dialogs, tooltips, status messages, the command palette, etc. are shown in 4 languages
  - The command palette can be searched in languages other than the display language (e.g. searching "保存" works in English UI)
  - Untitled tab names, line/column, character counts, and commit dates follow the display language
  - The translation mechanism is the generic crate `sagamicode-i18n`. System language detection uses `GetUserDefaultLocaleName` on Windows and `LC_ALL` / `LC_MESSAGES` / `LANG` elsewhere. Traditional Chinese locales are treated as Simplified Chinese
  - SagamiCode-specific strings live in `translations.rs` on the UI side
  - Editor font fallbacks include Microsoft YaHei, Malgun Gothic, etc., so Chinese and Korean text display correctly

## Git Integration (Source Control Panel)

This works by invoking the git command (no libgit2). It targets the repository containing the current tab's file, or the explorer root's repository for untitled tabs and the like. Files outside a repository, or environments without git, simply work as a normal editor.

When the explorer is opened, its root changes, or the app starts with the explorer open, git state (change list, branch, ahead/behind) and the history graph are preloaded in the background, so the Source Control panel displays instantly. It also updates automatically on tab switches, saves, and git operations, and external git operations (e.g. in a terminal) are detected via `.git` changes and reflected within about 2 seconds.

Open or close the panel with any of:

- The "Source Control" tab at the right of the menu bar
- The View menu
- Ctrl+Shift+G

### Branch Switching and Creation

- Open the dialog from the branch name in the status bar, the branch row in the Source Control panel, or "Git: Switch/Create Branch" in the command palette
- Lists local and remote-tracking branches; click to switch. Remote branches create a local tracking branch with the same name and switch to it
- Create a new branch from the input field at the bottom of the dialog and switch to it (IME supported)
- If there are unsaved tabs, you are asked to save first. If working tree changes conflict, git refuses the switch and the reason is shown in the dialog (changes are not lost). Detached HEAD is indicated as such

### Committing

- The message field supports IME and shows the branch name as its placeholder, with a blue commit button beside it. Ctrl+Enter also commits
- The "∨" dropdown offers "Commit and Push" and "Commit and Sync"
- Only staged changes are committed. If nothing is staged, a message says so and nothing is committed (to prevent unintended files from slipping in)

### Change List

- Split into "Staged Changes" and "Changes". Each row and heading shows added/deleted line totals (e.g. `+12 -3`)
- Status badge colors:

  | Badge | Color | Meaning |
  |---|---|---|
  | M | Yellow | Modified |
  | U / A | Green | Untracked / Added |
  | D | Red | Deleted |

- Clicking opens a diff tab (read-only): additions on green, deletions on red, with old/new line numbers and syntax highlighting. Display is capped at 5,000 lines, with the rest omitted
- Hovering a row shows action buttons: open file / stage (+) / unstage (−) / discard (with a confirmation dialog)

### Stash

- A stash list (message, branch at creation, date) appears below the change list
- "Stash changes" stashes current changes with an optional message (IME supported). Enabling "Include untracked files" also stashes untracked files (ignored files are not included). Also available as "Git: Stash Changes" in the command palette
- Each stash can be Applied (kept), Popped (applied and dropped), or deleted (with confirmation). Applied changes return unstaged
- On conflict, the reason and conflicting files are shown in the panel and the stash is kept (including for Pop). Conflicts with working tree changes or untracked files never overwrite anything; nothing is lost
- If unsaved tabs exist inside the repository, you are asked to save before stashing or applying

### Graph

- Commit history shown with a vertical line and dots, plus branch badges (collapsed to "+n" when there are many; hover to see all) and author names
- The heading row has sync / pull / push / refresh buttons and ahead/behind counts
- Hovering a commit shows a card with the author's avatar (the real GitHub avatar for yourself when logged in or for noreply-email authors, initials otherwise), name, email, message, date, and short hash
- Clicking a commit shows its details (hash, date). "Preview current file at this revision" lets you preview and restore past versions

### Other

- **Background execution**: git operations run in the background with buttons disabled while running; results appear in the status bar. After operations like pull, the history graph and change list update immediately
- **Status bar**: shows the branch name and change state (● = uncommitted changes or untracked files present)
- **Per-line diff gutter**: the left gutter shows per-line differences against the last commit (HEAD): green = added, yellow = modified, red = deleted. The same markers appear in the minimap
- **Auto-commit on save** (when enabled in Settings): manually saving a file runs `add` + `commit` for that file only, with the message "date/time filename updated"
- **File history** (the "History" tab at the right of the menu bar, or the View menu)
  - Shows the commit history of the current file
  - Click to preview past versions
  - "Restore this version" restores it (the tab becomes unsaved afterwards)
- **Authentication**: when logged in to GitHub, that token is used for HTTPS authentication on pull / push / sync (the token never appears on command lines or in URLs). When not logged in, git's credential helper is used. SSH remotes are unaffected
- **Repositories owned by someone else**: repositories whose owner differs from the current user (git's "detected dubious ownership", e.g. folders brought from another account or PC) work normally; only repositories opened in the app are allowed, and the global config (`~/.gitconfig`) is not modified

## GitHub Integration

- **Login**: from the GitHub card in Settings, the login button in the top bar, or the first-run setup. It uses OAuth Device Flow, so you never type your password into the app. Starting login opens a dedicated auth-code dialog (large code display with a copy button); enter the code in your browser to authorize. The dialog closes automatically when authorization completes
- **Token storage**: stored in the Windows Credential Manager on Windows, and refreshed automatically when it expires. Logging out deletes it
- **Account display**: your avatar and username appear in the top bar (avatar only when the window is narrow). Real avatars also appear in the history graph hover cards
- **Pull/push authentication**: while logged in, the token is used for HTTPS authentication
- **Gist sharing**: "GitHub: Share as Gist" in the command palette creates a public or private Gist from the current tab (or the selection, if any) and copies the URL to the clipboard
- **Issue/PR list**: "GitHub: Issue / PR List" in the command palette lists open Issues and PRs in the current repository. Click to open in the browser

## Keyboard Shortcuts

### Files and Tabs

| Key | Action |
|---|---|
| Ctrl+N / Ctrl+T | New tab |
| Ctrl+O | Open |
| Ctrl+S | Save |
| Ctrl+Shift+S | Save As |
| Ctrl+W | Close tab |
| Ctrl+Tab | Next tab |
| Alt+F / E / V | File / Edit / View menus |
| Tab / ↑ / ↓ | Switch template (New Project dialog) |

### Editing

| Key | Action |
|---|---|
| Ctrl+A / C / X / V | Select all / Copy / Cut / Paste |
| Ctrl+Z / Ctrl+Y | Undo / Redo |
| Ctrl+F / Ctrl+H | Find / Replace |
| Arrows / Home / End / PageUp / PageDown | Move cursor (Shift to select) |
| Ctrl+Shift+D | Duplicate line |
| Alt+↑ / Alt+↓ | Move line up / down |
| Ctrl+/ | Toggle comment |
| Ctrl+Shift+K | Delete line |
| Ctrl+Enter / Ctrl+Shift+Enter | Insert line below / above (while editing) |

### View and Panels

| Key | Action |
|---|---|
| Ctrl++ / Ctrl+- / Ctrl+0 | Zoom in / out / reset |
| Ctrl+Shift+P | Command palette |
| Ctrl+P | File search |
| Ctrl+Shift+E | Toggle explorer panel |
| Ctrl+Shift+G | Toggle Source Control panel |
| Ctrl+` | Toggle terminal panel |
| Ctrl+Shift+V | Switch Markdown view mode (edit → split → preview) |
| Ctrl+\ | Split editor (duplicate current tab to the other pane) |
| Ctrl+1 / Ctrl+2 | Focus left / right pane |

### Terminal and Git

| Key | Action |
|---|---|
| Ctrl+Shift+C / Ctrl+Shift+V | Copy / paste in terminal (paste also via right-click) |
| Ctrl+Enter | Commit (while typing in the message field) |

## Settings and Data Locations

| File | Contents |
|---|---|
| `config.toml` | Settings |
| `session.toml` | Session |
| `recovery.toml` | Crash recovery |

The folder is `%APPDATA%/SagamiCode/` on Windows and `~/.config/SagamiCode/` on other platforms. All files are TOML. Legacy `config.txt` / `session.txt` / `recovery.txt` files are migrated automatically.

### Migrating from the old SagamiNote folder

This app was renamed from SagamiNote. If these files don't exist in the new folder but exist in the old `SagamiNote` folder, they are copied over automatically on first launch. The old folder is not deleted, except that the recovery file is removed from both folders once it is recovered or discarded.

## Development

Rust (with edition 2024 support) is required.

```sh
cargo run -p sagamicode-ui   # binary name: sagami-code
cargo build --release -p sagamicode-ui
cargo test --workspace
cargo check --workspace
cargo check --workspace --tests
```

On Linux, GPUI requires the following packages before building (Debian/Ubuntu example).

```sh
sudo apt install libasound2-dev libfontconfig-dev libwayland-dev \
  libx11-xcb-dev libxkbcommon-x11-dev libssl-dev libzstd-dev \
  libvulkan1 mesa-vulkan-drivers
```

On macOS, Xcode Command Line Tools are enough to build.

Settings are stored in `%APPDATA%\SagamiCode` on Windows,
`~/Library/Application Support/SagamiCode` on macOS, and
`$XDG_CONFIG_HOME/SagamiCode` on Linux (`~/.config/SagamiCode` if unset).

File associations are Windows-only. The GitHub token is stored in the
Windows Credential Manager on Windows, and in a 0600-permission file in
the settings directory on other OSes.

The Cargo workspace is organized as follows.

| Crate | Role |
|---|---|
| `crates/sagamicode-core` | Editing engine (rope text buffer), line operations, find/replace, encoding detection, display width calculation |
| `crates/sagamicode-md` | Markdown parser (AST for preview, GitHub alerts supported) |
| `crates/sagamicode-git` | Git integration (invoking git commands: change list, diff stats, history graph, git init, etc.) |
| `crates/sagamicode-config` | Persistence for settings, session, recovery, and history (TOML, with migration from the legacy txt format) |
| `crates/sagamicode-syntax` | Syntax highlighting tokenizer (generic; reusable in other projects) |
| `crates/sagamicode-templates` | Project templates for each language (generic; reusable in other projects) |
| `crates/sagamicode-i18n` | Generic multilingual mechanism (language detection, translation table lookup, parameter interpolation; reusable in other projects) |
| `crates/sagamicode-github` | GitHub integration (Device Flow login, token storage, Gist, Issue/PR, avatar/image fetching) |
| `crates/sagamicode-terminal` | Terminal PTY sessions and ANSI/VT emulation (GPUI-independent; reusable in other projects) |
| `crates/sagamicode-ui` | The GPUI app itself (binary `sagami-code`, including icon assets) |

The gpui dependency is confined to the ui crate, so core / md / git / config / syntax / i18n / terminal / github can be unit-tested without gpui.

## License

MIT. Icons use Google Material Symbols (Apache-2.0) and original line icons (branch / check / chevron_down / refresh / undo / diff / language, etc.).
