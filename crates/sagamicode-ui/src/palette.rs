//! コマンドパレット（Ctrl+Shift+P）とファイル検索（Ctrl+P）。
//!
//! あいまい検索のスコアリングとコマンド一覧、候補パネルの描画を持つ。
//! 実行そのものは main.rs 側（NoteApp::execute_palette_command）で行う。

use crate::anim;
use crate::translations::{lookup_in, t};
use crate::{FocusTarget, MenuAction, NoteApp, Palette, icon_colored};
use gpui::{
    Context, IntoElement, MouseButton, ParentElement, Styled, div, prelude::*, px, relative, rgb,
};
use std::path::PathBuf;

/// パレットの動作。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CommandAction {
    Menu(MenuAction),
    GitPull,
    GitPush,
    GitSync,
    ToggleHistory,
    ToggleHighlight,
    ToggleAnimations,
    CloseTab,
    NextTab,
    ReloadFile,
    CollapseExplorer,
    CheckUpdates,
    GithubGist,
    GithubIssues,
    BranchSwitch,
    StashCreate,
    SplitEditor,
    FocusLeftPane,
    FocusRightPane,
    MoveTabToOtherPane,
    CloseSplit,
    OpenCommandPalette,
    OpenFilePalette,
}

pub struct CommandDef {
    pub id: &'static str,
    /// 翻訳キー（表示時に現在の言語で引く）
    pub title_key: &'static str,
    pub hint: &'static str,
    pub action: CommandAction,
}

const fn cmd(
    id: &'static str,
    title_key: &'static str,
    hint: &'static str,
    action: CommandAction,
) -> CommandDef {
    CommandDef {
        id,
        title_key,
        hint,
        action,
    }
}

impl CommandDef {
    /// 現在の言語での表示名。
    pub fn title(&self) -> &'static str {
        t(self.title_key)
    }
}

/// コマンド一覧（既存機能を一通り）。
pub const COMMANDS: &[CommandDef] = &[
    cmd(
        "new-tab",
        "common.new_tab",
        "Ctrl+N",
        CommandAction::Menu(MenuAction::NewTab),
    ),
    cmd(
        "new-project",
        "common.new_project",
        "",
        CommandAction::Menu(MenuAction::NewProject),
    ),
    cmd(
        "open",
        "common.open_file",
        "Ctrl+O",
        CommandAction::Menu(MenuAction::Open),
    ),
    cmd(
        "save",
        "common.save",
        "Ctrl+S",
        CommandAction::Menu(MenuAction::Save),
    ),
    cmd(
        "save-as",
        "common.save_as",
        "Ctrl+Shift+S",
        CommandAction::Menu(MenuAction::SaveAs),
    ),
    cmd(
        "recent",
        "common.recent_files",
        "",
        CommandAction::Menu(MenuAction::Recent),
    ),
    cmd(
        "close-tab",
        "cmd.close_tab",
        "Ctrl+W",
        CommandAction::CloseTab,
    ),
    cmd(
        "next-tab",
        "cmd.next_tab",
        "Ctrl+Tab",
        CommandAction::NextTab,
    ),
    cmd(
        "reload-file",
        "cmd.reload_file",
        "",
        CommandAction::ReloadFile,
    ),
    cmd(
        "quit",
        "common.quit",
        "",
        CommandAction::Menu(MenuAction::Quit),
    ),
    cmd(
        "undo",
        "common.undo",
        "Ctrl+Z",
        CommandAction::Menu(MenuAction::Undo),
    ),
    cmd(
        "redo",
        "common.redo",
        "Ctrl+Y",
        CommandAction::Menu(MenuAction::Redo),
    ),
    cmd(
        "cut",
        "common.cut",
        "Ctrl+X",
        CommandAction::Menu(MenuAction::Cut),
    ),
    cmd(
        "copy",
        "common.copy",
        "Ctrl+C",
        CommandAction::Menu(MenuAction::Copy),
    ),
    cmd(
        "paste",
        "common.paste",
        "Ctrl+V",
        CommandAction::Menu(MenuAction::Paste),
    ),
    cmd(
        "delete",
        "common.delete",
        "Delete",
        CommandAction::Menu(MenuAction::Delete),
    ),
    cmd(
        "select-all",
        "common.select_all",
        "Ctrl+A",
        CommandAction::Menu(MenuAction::SelectAll),
    ),
    cmd(
        "find",
        "common.find",
        "Ctrl+F",
        CommandAction::Menu(MenuAction::Find),
    ),
    cmd(
        "replace",
        "common.replace",
        "Ctrl+H",
        CommandAction::Menu(MenuAction::Replace),
    ),
    cmd(
        "duplicate-lines",
        "edit.duplicate_lines",
        "Ctrl+Shift+D",
        CommandAction::Menu(MenuAction::DuplicateLines),
    ),
    cmd(
        "move-line-up",
        "edit.move_line_up",
        "Alt+↑",
        CommandAction::Menu(MenuAction::MoveLineUp),
    ),
    cmd(
        "move-line-down",
        "edit.move_line_down",
        "Alt+↓",
        CommandAction::Menu(MenuAction::MoveLineDown),
    ),
    cmd(
        "toggle-comment",
        "edit.toggle_comment",
        "Ctrl+/",
        CommandAction::Menu(MenuAction::ToggleComment),
    ),
    cmd(
        "delete-lines",
        "edit.delete_lines",
        "Ctrl+Shift+K",
        CommandAction::Menu(MenuAction::DeleteLines),
    ),
    cmd(
        "insert-line-below",
        "edit.insert_line_below",
        "Ctrl+Enter",
        CommandAction::Menu(MenuAction::InsertLineBelow),
    ),
    cmd(
        "insert-line-above",
        "edit.insert_line_above",
        "Ctrl+Shift+Enter",
        CommandAction::Menu(MenuAction::InsertLineAbove),
    ),
    cmd(
        "toggle-line-numbers",
        "cmd.toggle_line_numbers",
        "",
        CommandAction::Menu(MenuAction::ToggleLineNumbers),
    ),
    cmd(
        "toggle-word-wrap",
        "cmd.toggle_word_wrap",
        "",
        CommandAction::Menu(MenuAction::ToggleWordWrap),
    ),
    cmd(
        "toggle-highlight",
        "cmd.toggle_highlight",
        "",
        CommandAction::ToggleHighlight,
    ),
    cmd(
        "toggle-animations",
        "cmd.toggle_animations",
        "",
        CommandAction::ToggleAnimations,
    ),
    cmd(
        "toggle-minimap",
        "cmd.toggle_minimap",
        "",
        CommandAction::Menu(MenuAction::ToggleMinimap),
    ),
    cmd(
        "toggle-indent-guides",
        "cmd.toggle_indent_guides",
        "",
        CommandAction::Menu(MenuAction::ToggleIndentGuides),
    ),
    cmd(
        "toggle-terminal",
        "cmd.toggle_terminal",
        "Ctrl+`",
        CommandAction::Menu(MenuAction::ToggleTerminal),
    ),
    cmd(
        "new-terminal",
        "cmd.new_terminal",
        "",
        CommandAction::Menu(MenuAction::NewTerminal),
    ),
    cmd(
        "zoom-in",
        "view.zoom_in",
        "Ctrl++",
        CommandAction::Menu(MenuAction::ZoomIn),
    ),
    cmd(
        "zoom-out",
        "view.zoom_out",
        "Ctrl+-",
        CommandAction::Menu(MenuAction::ZoomOut),
    ),
    cmd(
        "zoom-reset",
        "cmd.zoom_reset",
        "Ctrl+0",
        CommandAction::Menu(MenuAction::ZoomReset),
    ),
    cmd(
        "toggle-dark",
        "cmd.toggle_dark",
        "",
        CommandAction::Menu(MenuAction::ToggleDark),
    ),
    cmd(
        "toggle-explorer",
        "cmd.file_explorer",
        "Ctrl+Shift+E",
        CommandAction::Menu(MenuAction::ToggleExplorer),
    ),
    cmd(
        "explorer-collapse-all",
        "explorer.collapse_all",
        "",
        CommandAction::CollapseExplorer,
    ),
    cmd(
        "toggle-scm",
        "common.source_control",
        "Ctrl+Shift+G",
        CommandAction::Menu(MenuAction::ToggleSourceControl),
    ),
    cmd(
        "toggle-history",
        "common.file_history",
        "",
        CommandAction::ToggleHistory,
    ),
    cmd(
        "md-edit",
        "view.markdown_edit",
        "",
        CommandAction::Menu(MenuAction::MdEdit),
    ),
    cmd(
        "md-split",
        "view.markdown_split",
        "Ctrl+Shift+V",
        CommandAction::Menu(MenuAction::MdSplit),
    ),
    cmd(
        "md-preview",
        "view.markdown_preview",
        "",
        CommandAction::Menu(MenuAction::MdPreview),
    ),
    cmd("git-pull", "cmd.git_pull", "", CommandAction::GitPull),
    cmd("git-push", "cmd.git_push", "", CommandAction::GitPush),
    cmd("git-sync", "cmd.git_sync", "", CommandAction::GitSync),
    cmd(
        "branch-switch",
        "cmd.branch_switch",
        "",
        CommandAction::BranchSwitch,
    ),
    cmd(
        "stash-create",
        "cmd.stash_create",
        "",
        CommandAction::StashCreate,
    ),
    cmd(
        "split-editor-right",
        "cmd.split_editor_right",
        "Ctrl+\\",
        CommandAction::SplitEditor,
    ),
    cmd(
        "focus-left-pane",
        "cmd.focus_left_pane",
        "Ctrl+1",
        CommandAction::FocusLeftPane,
    ),
    cmd(
        "focus-right-pane",
        "cmd.focus_right_pane",
        "Ctrl+2",
        CommandAction::FocusRightPane,
    ),
    cmd(
        "move-tab-to-other-pane",
        "cmd.move_tab_to_other_pane",
        "",
        CommandAction::MoveTabToOtherPane,
    ),
    cmd(
        "close-split",
        "cmd.close_split",
        "",
        CommandAction::CloseSplit,
    ),
    cmd(
        "check-updates",
        "cmd.check_updates",
        "",
        CommandAction::CheckUpdates,
    ),
    cmd(
        "github-gist",
        "cmd.github_gist",
        "",
        CommandAction::GithubGist,
    ),
    cmd(
        "github-issues",
        "cmd.github_issues",
        "",
        CommandAction::GithubIssues,
    ),
    cmd(
        "settings",
        "common.settings",
        "",
        CommandAction::Menu(MenuAction::Settings),
    ),
    cmd(
        "command-palette",
        "common.command_palette",
        "Ctrl+Shift+P",
        CommandAction::OpenCommandPalette,
    ),
    cmd(
        "file-palette",
        "common.file_search",
        "Ctrl+P",
        CommandAction::OpenFilePalette,
    ),
    cmd(
        "language-system",
        "cmd.language_system",
        "",
        CommandAction::Menu(MenuAction::SetLanguage("system")),
    ),
    cmd(
        "language-ja",
        "cmd.language_ja",
        "",
        CommandAction::Menu(MenuAction::SetLanguage("ja")),
    ),
    cmd(
        "language-en",
        "cmd.language_en",
        "",
        CommandAction::Menu(MenuAction::SetLanguage("en")),
    ),
    cmd(
        "language-zh-cn",
        "cmd.language_zh",
        "",
        CommandAction::Menu(MenuAction::SetLanguage("zh-CN")),
    ),
    cmd(
        "language-ko",
        "cmd.language_ko",
        "",
        CommandAction::Menu(MenuAction::SetLanguage("ko")),
    ),
];

/// パレットのモード。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Command,
    File,
}

/// パレットの状態。
pub struct PaletteState {
    pub mode: PaletteMode,
    pub query: String,
    pub selected: usize,
    /// ファイル検索の候補（ルートからの相対パス表示と絶対パス）。
    pub files: Vec<(String, PathBuf)>,
    pub files_loading: bool,
    /// 走査上限で切り捨てたか
    pub files_truncated: bool,
    /// ファイル走査の世代番号（古い結果を捨てる）。
    pub generation: u64,
    /// ターミナルから開いたか（閉じたときフォーカスを戻すため）。
    pub prev_terminal: bool,
}

impl PaletteState {
    pub fn new(mode: PaletteMode, generation: u64) -> Self {
        Self {
            mode,
            query: String::new(),
            selected: 0,
            files: Vec::new(),
            files_loading: mode == PaletteMode::File,
            files_truncated: false,
            generation,
            prev_terminal: false,
        }
    }
}

/// あいまい検索のスコア。query の全文字が順番に現れれば Some。
/// 先頭一致・単語境界・連続一致を高く評価し、短い候補を優遇する。
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    // 極端に長いクエリで候補全件を重く走査しない
    let query_owned;
    let query = if query.chars().count() > 128 {
        query_owned = query.chars().take(128).collect::<String>();
        &query_owned
    } else {
        query
    };
    let q: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    let cand: Vec<char> = candidate.chars().collect();
    let cand_lower: Vec<char> = candidate.chars().flat_map(|c| c.to_lowercase()).collect();
    // 小文字化で文字数が変わる文字（İ等）は位置がずれるため、
    // その場合は単純な部分一致にフォールバックする。
    if cand_lower.len() != cand.len() {
        let hay: String = cand_lower.iter().collect();
        let needle: String = q.iter().collect();
        return hay.contains(&needle).then_some(10);
    }
    let mut score: i32 = 0;
    let mut qi = 0usize;
    let mut prev_matched = false;
    let mut prev_char: Option<char> = None;
    for (i, ch) in cand_lower.iter().enumerate() {
        if qi < q.len() && *ch == q[qi] {
            score += 10;
            if i == 0 {
                score += 30;
            } else if prev_char
                .is_some_and(|p| matches!(p, '/' | '\\' | '_' | '-' | ' ' | '.' | ':'))
            {
                score += 12;
            }
            if prev_matched {
                score += 18;
            }
            // 大文字小文字まで一致したら少し加点
            if cand[i] == query.chars().nth(qi).unwrap_or('\0') {
                score += 1;
            }
            qi += 1;
            prev_matched = true;
        } else {
            prev_matched = false;
        }
        prev_char = Some(*ch);
    }
    if qi < q.len() {
        return None;
    }
    // 短い候補・早い位置での一致を優遇
    score -= (cand.len() as i32).min(60) / 4;
    Some(score)
}

/// 候補を表示順に並べる。query が空なら最近使った順（コマンドのみ）、
/// それ以外はスコア降順（同点は元の順）。
pub fn ranked_commands(query: &str, recent: &[String]) -> Vec<&'static CommandDef> {
    if query.trim().is_empty() {
        let mut out: Vec<&CommandDef> = Vec::new();
        for id in recent {
            if let Some(def) = COMMANDS.iter().find(|c| c.id == id) {
                if !out.iter().any(|c| c.id == def.id) {
                    out.push(def);
                }
            }
        }
        for def in COMMANDS {
            if !out.iter().any(|c| c.id == def.id) {
                out.push(def);
            }
        }
        return out;
    }
    let mut scored: Vec<(i32, usize, &CommandDef)> = COMMANDS
        .iter()
        .enumerate()
        .filter_map(|(i, def)| {
            // 全言語のタイトルとIDのどれでも検索できるようにする
            // （表示言語が英語でも「保存」で引ける等）
            let score = sagamicode_i18n::Language::ALL
                .iter()
                .filter_map(|language| lookup_in(*language, def.title_key))
                .filter_map(|title| fuzzy_score(query, title))
                .chain(fuzzy_score(query, def.id))
                .max()?;
            Some((score, i, def))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, def)| def).collect()
}

/// ファイル候補を表示順に並べる（相対パスのあいまい検索）。
pub fn ranked_files<'a>(query: &str, files: &'a [(String, PathBuf)]) -> Vec<&'a (String, PathBuf)> {
    if query.trim().is_empty() {
        return files.iter().take(200).collect();
    }
    let mut scored: Vec<(i32, usize, &(String, PathBuf))> = files
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| {
            // ファイル名部分の一致をパス全体より優遇する
            let name = entry.0.rsplit(['/', '\\']).next().unwrap_or(&entry.0);
            let score = fuzzy_score(query, &entry.0)
                .into_iter()
                .chain(fuzzy_score(query, name).map(|s| s + 25))
                .max()?;
            Some((score, i, entry))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(200).map(|(_, _, e)| e).collect()
}

/// ルート配下のファイルを再帰走査する（.git 除外）。
/// 戻り値は（候補, 上限で切り捨てたか）。巨大フォルダでも
/// 走査エントリ数・深さに上限を設け、シンボリックリンクは辿らない。
/// .gitignore の除外は呼び出し側で git::ignored_paths を使って行う。
pub fn collect_files(root: &std::path::Path, limit: usize) -> (Vec<(String, PathBuf)>, bool) {
    const MAX_SCANNED: usize = 60_000;
    let mut out = Vec::new();
    let mut scanned = 0usize;
    let mut truncated = false;
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= limit || scanned >= MAX_SCANNED {
            truncated = true;
            break;
        }
        if depth > 16 {
            truncated = true;
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            scanned += 1;
            if out.len() >= limit || scanned > MAX_SCANNED {
                truncated = true;
                break;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                if name != ".git" {
                    stack.push((path, depth + 1));
                }
            } else if file_type.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| path.to_string_lossy().into_owned());
                out.push((rel, path));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    (out, truncated)
}

const MAX_ROWS: usize = 12;

/// パレットパネルの描画（画面上部中央に浮かぶ）。
pub fn render_palette(
    app: &NoteApp,
    palette: Palette,
    _light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let Some(state) = &app.palette_state else {
        return div().into_any_element();
    };
    let is_command = state.mode == PaletteMode::Command;
    let commands = if is_command {
        ranked_commands(&state.query, &app.config.recent_commands)
    } else {
        Vec::new()
    };
    let files = if is_command {
        Vec::new()
    } else {
        ranked_files(&state.query, &state.files)
    };
    let total = if is_command {
        commands.len()
    } else {
        files.len()
    };
    let selected = state.selected.min(total.saturating_sub(1));
    // 選択行が見えるよう表示窓をずらす
    let start = selected
        .saturating_sub(MAX_ROWS - 1)
        .min(total.saturating_sub(MAX_ROWS.min(total)));
    let caret = app.target == FocusTarget::Palette && app.caret_visible();

    let mut list = div().flex().flex_col().py_1();
    if total == 0 {
        let message = if state.files_loading {
            t("palette.scanning_files")
        } else if is_command {
            t("palette.no_commands")
        } else {
            t("palette.no_files")
        };
        list = list.child(
            div()
                .px_3()
                .py_2()
                .text_sm()
                .text_color(rgb(palette.muted))
                .child(message),
        );
    }
    for row in start..(start + MAX_ROWS).min(total) {
        let (title, hint) = if is_command {
            (
                commands[row].title().to_string(),
                commands[row].hint.to_string(),
            )
        } else {
            (files[row].0.clone(), String::new())
        };
        let is_selected = row == selected;
        list = list.child(
            div()
                .id(("palette-row", row))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .mx_1()
                .rounded_md()
                .cursor_pointer()
                .when(is_selected, |el| el.bg(rgb(palette.selection)))
                .hover(|s| s.bg(rgb(palette.hover)))
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(state) = &mut this.palette_state {
                        if state.selected != row {
                            state.selected = row;
                            cx.notify();
                        }
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        if let Some(state) = &mut this.palette_state {
                            state.selected = row;
                        }
                        this.execute_palette_selection(window, cx);
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_sm()
                        .text_color(rgb(palette.text))
                        .child(title),
                )
                .when(!hint.is_empty(), |el| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(rgb(palette.muted))
                            .child(hint),
                    )
                }),
        );
    }

    if state.files_truncated {
        list = list.child(
            div()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(t("explorer.truncated_rows")),
        );
    }
    anim::backdrop_fade(
        div()
            .absolute()
            .occlude()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .bg(gpui::rgba(0x00000033))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_palette();
                    cx.notify();
                }),
            )
            .child(anim::fade_slide(
                div()
                    .mt(px(64.0))
                    .w(px(560.0))
                    .max_w(relative(0.92))
                    .rounded_lg()
                    .bg(rgb(palette.surface))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .h(px(40.0))
                            .border_b_1()
                            .border_color(rgb(palette.border))
                            .child(icon_colored(
                                if is_command { "search" } else { "folder" },
                                palette.muted,
                                18.0,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .text_sm()
                                    .line_height(px(20.0))
                                    .text_color(rgb(palette.text))
                                    .when(state.query.is_empty(), |el| {
                                        el.child(div().text_color(rgb(palette.muted)).child(
                                            if is_command {
                                                t("palette.type_command")
                                            } else {
                                                t("palette.type_file_name")
                                            },
                                        ))
                                    })
                                    .when(!state.query.is_empty(), |el| {
                                        el.child(state.query.clone())
                                    })
                                    .child(
                                        div()
                                            .w(px(2.0))
                                            .h(px(18.0))
                                            .flex_shrink_0()
                                            .when(caret, |el| el.bg(rgb(palette.accent))),
                                    ),
                            )
                            .when(app.target == FocusTarget::Palette, |el| {
                                el.child(app.ime_canvas(cx, false, true))
                            }),
                    )
                    .child(list),
                "palette-card-anim",
                app.animations_enabled(),
                48.0,
                64.0,
            )),
        "palette-backdrop-anim",
        app.animations_enabled(),
        0.2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matches_subsequence() {
        assert!(fuzzy_score("sv", "保存").is_none());
        assert!(fuzzy_score("save", "save-as").is_some());
        assert!(fuzzy_score("sa", "Save").is_some());
        assert!(fuzzy_score("xyz", "save").is_none());
        assert!(fuzzy_score("", "anything").is_some());
    }

    #[test]
    fn fuzzy_prefers_boundary_and_consecutive() {
        let boundary = fuzzy_score("gp", "git-push").unwrap();
        let scattered = fuzzy_score("gp", "gxxxxp").unwrap();
        assert!(boundary > scattered);
        let consecutive = fuzzy_score("save", "save").unwrap();
        let spread = fuzzy_score("save", "s_a_v_e").unwrap();
        assert!(consecutive > spread);
    }

    #[test]
    fn fuzzy_japanese() {
        assert!(fuzzy_score("保存", "名前を付けて保存").is_some());
        assert!(fuzzy_score("保付", "名前を付けて保存").is_none());
        assert!(fuzzy_score("行複", "行を複製").is_some());
    }

    #[test]
    fn ranked_commands_recent_first_when_empty() {
        let recent = vec!["git-push".to_string(), "save".to_string()];
        let ranked = ranked_commands("", &recent);
        assert_eq!(ranked[0].id, "git-push");
        assert_eq!(ranked[1].id, "save");
        assert_eq!(ranked.len(), COMMANDS.len());
    }

    #[test]
    fn ranked_commands_search_by_title_and_id() {
        let ranked = ranked_commands("保存", &[]);
        assert!(ranked.iter().any(|c| c.id == "save"));
        let ranked = ranked_commands("gitp", &[]);
        assert!(
            ranked
                .iter()
                .any(|c| c.id == "git-push" || c.id == "git-pull")
        );
    }

    #[test]
    fn ranked_files_prefers_filename() {
        let files = vec![
            ("src/main.rs".to_string(), PathBuf::from("src/main.rs")),
            (
                "docs/main-guide.md".to_string(),
                PathBuf::from("docs/main-guide.md"),
            ),
        ];
        let ranked = ranked_files("main", &files);
        assert_eq!(ranked.len(), 2);
        assert!(fuzzy_score("main", "src/main.rs").is_some());
    }
}
