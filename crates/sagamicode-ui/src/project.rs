//! 「新しいプロジェクトを作成」ダイアログとテンプレート生成。
//!
//! 名前＋場所（親フォルダ）＋テンプレートを選んでフォルダを作り、
//! エクスプローラーのルートをそこに設定して README 等を開く。
//! 既存フォルダが空でない場合は上書きせず警告する。

use crate::anim;
#[cfg(windows)]
use crate::file_dialog;
use crate::tooltip::text_tooltip;
use crate::translations::{t, tf};
use crate::{FocusTarget, NoteApp, Palette, cursor_bar, git, icon, utf16_to_byte};
use gpui::{
    Context, IntoElement, MouseButton, ParentElement, Styled, div, prelude::*, px, relative, rgb,
};
use std::io::Write;
use std::path::{Path, PathBuf};

/// プロジェクトテンプレート。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProjectTemplate {
    /// 空フォルダだけ作る。
    Empty,
    /// Rust（Cargo.toml＋src/main.rs＋README＋.gitignore）。
    Rust,
    /// Gitリポジトリ初期化（git init＋README＋.gitignore）。
    Git,
    /// Rust＋Git初期化。
    RustGit,
}

impl ProjectTemplate {
    const ALL: [ProjectTemplate; 4] = [
        ProjectTemplate::Empty,
        ProjectTemplate::Rust,
        ProjectTemplate::Git,
        ProjectTemplate::RustGit,
    ];

    fn id(self) -> &'static str {
        match self {
            ProjectTemplate::Empty => "project-template-empty",
            ProjectTemplate::Rust => "project-template-rust",
            ProjectTemplate::Git => "project-template-git",
            ProjectTemplate::RustGit => "project-template-rust-git",
        }
    }

    fn icon_name(self) -> &'static str {
        match self {
            ProjectTemplate::Empty => "folder",
            ProjectTemplate::Rust => "description",
            ProjectTemplate::Git => "branch",
            ProjectTemplate::RustGit => "branch",
        }
    }

    fn title_key(self) -> &'static str {
        match self {
            ProjectTemplate::Empty => "project.template_empty",
            ProjectTemplate::Rust => "project.template_rust",
            ProjectTemplate::Git => "project.template_git",
            ProjectTemplate::RustGit => "project.template_rust_git",
        }
    }

    fn desc_key(self) -> &'static str {
        match self {
            ProjectTemplate::Empty => "project.template_empty_desc",
            ProjectTemplate::Rust => "project.template_rust_desc",
            ProjectTemplate::Git => "project.template_git_desc",
            ProjectTemplate::RustGit => "project.template_rust_git_desc",
        }
    }

    /// Tab／↑↓キーでのテンプレート切替。
    pub fn cycled(self, reverse: bool) -> Self {
        let index = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        let next = if reverse {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        } else {
            (index + 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }

    fn is_rust(self) -> bool {
        matches!(self, ProjectTemplate::Rust | ProjectTemplate::RustGit)
    }

    fn is_git(self) -> bool {
        matches!(self, ProjectTemplate::Git | ProjectTemplate::RustGit)
    }
}

/// ダイアログの状態。
pub struct NewProjectState {
    pub name: String,
    /// プロジェクトフォルダを作る親フォルダ。
    pub location: PathBuf,
    pub template: ProjectTemplate,
    /// ダイアログ内に出すエラー（翻訳済み文字列）。
    pub error: Option<String>,
    /// 作成処理（git init等）をバックグラウンド実行中か。
    pub creating: bool,
}

/// 作成結果。
pub struct CreatedProject {
    pub root: PathBuf,
    /// 作成後に開くファイル（README等）。
    pub open_file: Option<PathBuf>,
    /// git init 失敗などの警告（プロジェクト自体は作成済み）。
    pub warning: Option<String>,
}

/// 作成エラー（翻訳キー＋詳細）。
#[derive(Debug)]
pub enum CreateError {
    InvalidName,
    PathTooLong,
    ParentMissing,
    ExistsNotEmpty,
    ExistsFile,
    Io(String),
}

impl CreateError {
    fn message(&self) -> String {
        match self {
            CreateError::InvalidName => t("project.error_invalid_name").to_string(),
            CreateError::PathTooLong => t("project.error_path_too_long").to_string(),
            CreateError::ParentMissing => t("project.error_parent_missing").to_string(),
            CreateError::ExistsNotEmpty => t("project.error_exists_not_empty").to_string(),
            CreateError::ExistsFile => t("project.error_exists_file").to_string(),
            CreateError::Io(error) => tf("project.error_create_failed", &[("error", error)]),
        }
    }
}

/// プロジェクト名として使えるか（フォルダ名として安全か）。
/// Windowsの禁止文字・予約名も弾く（実機はWindows前提）。
pub fn validate_project_name(name: &str) -> bool {
    // 前後の空白は勝手に取り除いて別名にしない
    if name != name.trim() || name.len() > 100 {
        return false;
    }
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    // ".git" というフォルダを作ると親がリポジトリ扱いになって壊れる
    if name.eq_ignore_ascii_case(".git") {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if name.chars().any(|c| {
        matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 0x20
    }) {
        return false;
    }
    // Windowsのデバイス予約名（拡張子付きも不可）
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return false;
    }
    if (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem[3..]
            .chars()
            .all(|c| matches!(c, '0'..='9' | '¹' | '²' | '³'))
    {
        return false;
    }
    if matches!(stem.as_str(), "CONIN$" | "CONOUT$") {
        return false;
    }
    true
}

/// Cargoパッケージ名として使える形に寄せる。
fn cargo_package_name(name: &str) -> String {
    let mut package: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while package.starts_with('-') || package.starts_with('_') {
        package.remove(0);
    }
    while package.ends_with('-') {
        package.pop();
    }
    // 連続ハイフンを畳む
    while package.contains("--") {
        package = package.replace("--", "-");
    }
    if package.is_empty() || package.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        package = format!("project-{package}");
        while package.ends_with('-') {
            package.pop();
        }
    }
    package
}

/// ファイルを新規作成して書く（既存ファイルは上書きしない）。
fn write_new_file(path: &Path, content: &str) -> Result<(), CreateError> {
    let mut file = std::fs::File::create_new(path)
        .map_err(|e| CreateError::Io(format!("{}: {e}", path.display())))?;
    file.write_all(content.as_bytes())
        .map_err(|e| CreateError::Io(format!("{}: {e}", path.display())))
}

/// テンプレートに従ってプロジェクトを作成する。
///
/// 既存フォルダが空でない場合は何も書かずに `ExistsNotEmpty` を返す。
/// 途中で失敗したら作成したものだけを後始末し、再試行できる状態に戻す。
/// git init は最後に行い、失敗は警告として返す。
pub fn create_project(
    location: &Path,
    name: &str,
    template: ProjectTemplate,
) -> Result<CreatedProject, CreateError> {
    if !validate_project_name(name) {
        return Err(CreateError::InvalidName);
    }
    if !location.is_dir() {
        return Err(CreateError::ParentMissing);
    }
    let root = location.join(name);
    // Windowsの従来パス長制限に余裕を持たせる
    if root.to_string_lossy().chars().count() > 220 {
        return Err(CreateError::PathTooLong);
    }
    let created_root = if root.exists() {
        if !root.is_dir() {
            return Err(CreateError::ExistsFile);
        }
        let mut entries = std::fs::read_dir(&root)
            .map_err(|e| CreateError::Io(format!("{}: {e}", root.display())))?;
        if entries.next().is_some() {
            return Err(CreateError::ExistsNotEmpty);
        }
        false
    } else {
        std::fs::create_dir(&root)
            .map_err(|e| CreateError::Io(format!("{}: {e}", root.display())))?;
        true
    };

    // 作成したパスを記録し、失敗時に逆順で消す
    let mut created: Vec<PathBuf> = Vec::new();
    fn write_tracked(
        created: &mut Vec<PathBuf>,
        path: PathBuf,
        content: &str,
    ) -> Result<(), CreateError> {
        write_new_file(&path, content)?;
        created.push(path);
        Ok(())
    }
    let result = (|| -> Result<Option<PathBuf>, CreateError> {
        let readme = format!("# {name}\n");
        if template.is_rust() {
            let package = cargo_package_name(name);
            write_tracked(
                &mut created,
                root.join("Cargo.toml"),
                &format!(
                    "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n"
                ),
            )?;
            let src = root.join("src");
            std::fs::create_dir(&src)
                .map_err(|e| CreateError::Io(format!("{}: {e}", src.display())))?;
            created.push(src.clone());
            write_tracked(
                &mut created,
                src.join("main.rs"),
                "fn main() {\n    println!(\"Hello, world!\");\n}\n",
            )?;
            write_tracked(&mut created, root.join(".gitignore"), "/target\n")?;
            write_tracked(&mut created, root.join("README.md"), &readme)?;
            Ok(Some(root.join("README.md")))
        } else if template.is_git() {
            write_tracked(
                &mut created,
                root.join(".gitignore"),
                "target/\nnode_modules/\n.DS_Store\n",
            )?;
            write_tracked(&mut created, root.join("README.md"), &readme)?;
            Ok(Some(root.join("README.md")))
        } else {
            Ok(None)
        }
    })();
    let open_file = match result {
        Ok(open_file) => open_file,
        Err(error) => {
            for path in created.iter().rev() {
                if path.is_dir() {
                    let _ = std::fs::remove_dir(path);
                } else {
                    let _ = std::fs::remove_file(path);
                }
            }
            if created_root {
                let _ = std::fs::remove_dir(&root);
            }
            return Err(error);
        }
    };

    let mut warning = None;
    if template.is_git() {
        if let Err(error) = git::init_repo(&root) {
            warning = Some(tf("project.git_init_failed", &[("error", &error)]));
        }
    }

    Ok(CreatedProject {
        root,
        open_file,
        warning,
    })
}

impl NoteApp {
    /// 「新しいプロジェクトを作成」ダイアログを開く。
    pub(crate) fn open_new_project_dialog(&mut self) {
        let location = self
            .explorer
            .root
            .clone()
            .filter(|root| root.is_dir())
            .or_else(|| {
                let saved = PathBuf::from(&self.config.explorer_root);
                (!self.config.explorer_root.is_empty() && saved.is_dir()).then_some(saved)
            })
            .or_else(home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        self.new_project = Some(NewProjectState {
            name: String::new(),
            location,
            template: ProjectTemplate::Empty,
            error: None,
            creating: false,
        });
        self.open_menu = None;
        self.show_recent = false;
        self.target = FocusTarget::NewProject;
        self.marked_utf16 = None;
    }

    pub(crate) fn close_new_project_dialog(&mut self) {
        // 作成中は閉じない（完了時に古い結果が新しいダイアログを
        // 閉じたり、エラーが行き場を失ったりするため）
        if self
            .new_project
            .as_ref()
            .is_some_and(|state| state.creating)
        {
            return;
        }
        self.new_project = None;
        self.marked_utf16 = None;
        if self.target == FocusTarget::NewProject {
            self.target = FocusTarget::Editor;
        }
    }

    /// 作成先の親フォルダを選ぶ。
    fn pick_new_project_location(&mut self, cx: &mut Context<Self>) {
        if self
            .new_project
            .as_ref()
            .is_some_and(|state| state.creating)
        {
            return;
        }
        #[cfg(windows)]
        {
            cx.spawn(async move |this, cx| {
                let picked = cx
                    .background_executor()
                    .spawn(async move { file_dialog::pick_folder_blocking() })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    match picked {
                        Ok(Some(path)) => {
                            if let Some(state) = &mut this.new_project {
                                state.location = path;
                                state.error = None;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => {
                            if let Some(state) = &mut this.new_project {
                                state.error = Some(t("msg.dialog_failed").to_string());
                            }
                        }
                    }
                    this.target = FocusTarget::NewProject;
                    cx.notify();
                });
            })
            .detach();
        }
        #[cfg(not(windows))]
        {
            let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(t("project.choose_location").into()),
            });
            cx.spawn(async move |this, cx| {
                if let Ok(Ok(Some(paths))) = receiver.await {
                    if let Some(path) = paths.into_iter().next() {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(state) = &mut this.new_project {
                                state.location = path;
                                state.error = None;
                            }
                            this.target = FocusTarget::NewProject;
                            cx.notify();
                        });
                    }
                }
            })
            .detach();
        }
    }

    /// ダイアログの「作成」を実行する（git init等はバックグラウンド）。
    pub(crate) fn confirm_new_project(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.new_project else {
            return;
        };
        if state.creating {
            return;
        }
        let name = state.name.clone();
        if !validate_project_name(&name) {
            state.error = Some(t("project.error_invalid_name").to_string());
            return;
        }
        state.error = None;
        state.creating = true;
        let location = state.location.clone();
        let template = state.template;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { create_project(&location, &name, template) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(created) => {
                        let project_name = created
                            .root
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        this.close_new_project_dialog();
                        // エクスプローラーを開いてルートを設定する
                        // （explorer_set_root がgit状態の先読みも行う）。
                        if !this.show_explorer || this.left_panel_closing {
                            this.toggle_explorer(cx);
                        }
                        this.explorer_set_root(created.root.clone(), cx);
                        if let Some(file) = created.open_file {
                            this.open_path(file, cx);
                        }
                        // ソース管理が新しいリポジトリを認識するよう再取得
                        this.refresh_scm(cx);
                        this.status = match created.warning {
                            Some(warning) => warning,
                            None => tf("project.created", &[("name", &project_name)]),
                        };
                    }
                    Err(error) => {
                        if let Some(state) = &mut this.new_project {
                            state.creating = false;
                            state.error = Some(error.message());
                        }
                        this.target = FocusTarget::NewProject;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// ホームフォルダ（場所の既定値用）。
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
}

/// ダイアログ描画。
pub fn render_new_project(
    app: &NoteApp,
    palette: Palette,
    light: bool,
    cx: &mut Context<NoteApp>,
) -> impl IntoElement {
    let Some(state) = &app.new_project else {
        return div().into_any_element();
    };
    let name = state.name.clone();
    let active = app.target == FocusTarget::NewProject;
    let (before, marked, after) = if active {
        if let Some(range) = &app.marked_utf16 {
            let start = utf16_to_byte(&name, range.start);
            let end = utf16_to_byte(&name, range.end);
            (
                name[..start].to_string(),
                name[start..end].to_string(),
                name[end..].to_string(),
            )
        } else {
            (name.clone(), String::new(), String::new())
        }
    } else {
        (name.clone(), String::new(), String::new())
    };
    let location_text = state.location.to_string_lossy().into_owned();
    let target_text = state
        .location
        .join(if name.trim().is_empty() {
            t("project.name_placeholder")
        } else {
            name.trim()
        })
        .to_string_lossy()
        .into_owned();
    let creating = state.creating;
    let selected = state.template;

    let mut templates = div().flex().flex_col().gap_2();
    for template in ProjectTemplate::ALL {
        let is_selected = template == selected;
        templates = templates.child(
            div()
                .id(template.id())
                .tooltip(text_tooltip(t(template.desc_key()), palette))
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(rgb(if is_selected {
                    palette.accent
                } else {
                    palette.border
                }))
                .bg(app.hover_bg(
                    template.id(),
                    is_selected.then_some(palette.selection),
                    palette.hover,
                ))
                .cursor_pointer()
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(template.id(), *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(state) = &mut this.new_project
                            && !state.creating
                        {
                            state.template = template;
                        }
                        this.target = FocusTarget::NewProject;
                        cx.notify();
                    }),
                )
                .child(icon(template.icon_name(), light, 20.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(palette.text))
                                .child(t(template.title_key())),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette.muted))
                                .truncate()
                                .child(t(template.desc_key())),
                        ),
                )
                .when(is_selected, |el| el.child(icon("check", light, 16.0))),
        );
    }

    let card = div()
        .w(px(520.0))
        .max_w(relative(0.94))
        .p_4()
        .rounded_lg()
        .bg(rgb(palette.surface))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(icon("note_add", light, 20.0))
                .child(
                    div()
                        .flex_1()
                        .text_color(rgb(palette.text))
                        .child(t("project.title")),
                )
                .child(
                    div()
                        .id("new-project-close")
                        .tooltip(text_tooltip(t("common.close"), palette))
                        .p_1()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(app.hover_bg("new-project-close", None, palette.hover))
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.set_hover("new-project-close", *hovered);
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.close_new_project_dialog();
                                cx.notify();
                            }),
                        )
                        .child(icon("close", light, 16.0)),
                ),
        )
        // プロジェクト名
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(t("project.name")),
                )
                .child(
                    div()
                        .relative()
                        .h(px(32.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(palette.accent))
                        .bg(rgb(palette.input))
                        .text_sm()
                        .text_color(rgb(palette.text))
                        .overflow_hidden()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.target = FocusTarget::NewProject;
                                cx.notify();
                            }),
                        )
                        .when(name.is_empty(), |el| {
                            el.child(
                                div()
                                    .whitespace_nowrap()
                                    .text_color(rgb(palette.muted))
                                    .child(t("project.name_placeholder")),
                            )
                        })
                        .child(div().whitespace_nowrap().child(before))
                        .when(!marked.is_empty(), |el| {
                            el.child(div().whitespace_nowrap().underline().child(marked))
                        })
                        .child(div().whitespace_nowrap().child(after))
                        .child(cursor_bar(20.0, palette, active && app.caret_visible()))
                        .when(active, |el| el.child(app.ime_canvas(cx, false, true))),
                ),
        )
        // 場所
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(t("project.location")),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(32.0))
                                .flex()
                                .items_center()
                                .px_2()
                                .rounded_md()
                                .border_1()
                                .border_color(rgb(palette.border))
                                .bg(rgb(palette.input))
                                .text_sm()
                                .text_color(rgb(palette.text))
                                .child(div().truncate().child(location_text)),
                        )
                        .child(
                            div()
                                .id("new-project-location")
                                .tooltip(text_tooltip(t("project.choose_location"), palette))
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .px_3()
                                .h(px(32.0))
                                .rounded_md()
                                .text_sm()
                                .text_color(rgb(palette.text))
                                .cursor_pointer()
                                .bg(app.hover_bg(
                                    "new-project-location",
                                    Some(palette.hover),
                                    palette.selection,
                                ))
                                .active(|s| s.opacity(0.85))
                                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                    this.set_hover("new-project-location", *hovered);
                                    cx.notify();
                                }))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.pick_new_project_location(cx);
                                        cx.notify();
                                    }),
                                )
                                .child(icon("folder_open", light, 16.0))
                                .child(t("project.choose_location")),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .truncate()
                        .child(tf("project.target_path", &[("path", &target_text)])),
                ),
        )
        // テンプレート
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(t("project.template")),
                )
                .child(templates),
        )
        .when_some(state.error.clone(), |el, error| {
            el.child(div().text_sm().text_color(rgb(0xf14c4c)).child(error))
        })
        // ボタン
        .child(
            div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(project_button(
                    app,
                    "new-project-cancel",
                    t("common.cancel"),
                    false,
                    palette,
                    cx,
                    |this, _| this.close_new_project_dialog(),
                ))
                .child(project_button(
                    app,
                    "new-project-create",
                    if creating {
                        t("project.creating")
                    } else {
                        t("project.create")
                    },
                    true,
                    palette,
                    cx,
                    |this, cx| this.confirm_new_project(cx),
                )),
        );

    let backdrop = div()
        .absolute()
        .occlude()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::rgba(0x00000066))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.close_new_project_dialog();
                cx.notify();
            }),
        )
        .child(anim::fade_slide(
            card,
            "new-project-card-anim",
            app.animations_enabled(),
            12.0,
            0.0,
        ));
    anim::backdrop_fade(
        backdrop,
        "new-project-backdrop-anim",
        app.animations_enabled(),
        0.4,
    )
    .into_any_element()
}

fn project_button(
    app: &NoteApp,
    id: &'static str,
    label: &'static str,
    primary: bool,
    palette: Palette,
    cx: &mut Context<NoteApp>,
    action: fn(&mut NoteApp, &mut Context<NoteApp>),
) -> impl IntoElement {
    div()
        .id(id)
        .flex_shrink_0()
        .px_4()
        .py_2()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .bg(app.hover_bg(
            id,
            Some(if primary {
                palette.accent
            } else {
                palette.hover
            }),
            anim::blend_rgb(
                if primary {
                    palette.accent
                } else {
                    palette.hover
                },
                if primary { 0xffffff } else { palette.text },
                0.14,
            ),
        ))
        .text_color(rgb(if primary { 0xffffff } else { palette.text }))
        .active(|s| s.opacity(0.85))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            this.set_hover(id, *hovered);
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                action(this, cx);
                cx.notify();
            }),
        )
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sagamicode-project-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn validate_name() {
        assert!(validate_project_name("my-project"));
        assert!(validate_project_name("プロジェクト"));
        assert!(!validate_project_name(""));
        assert!(!validate_project_name("  "));
        assert!(!validate_project_name("a/b"));
        assert!(!validate_project_name("a\\b"));
        assert!(!validate_project_name(".."));
        assert!(!validate_project_name(".git"));
        assert!(!validate_project_name(".GIT"));
        assert!(validate_project_name(".gitignore-proj"));
        assert!(!validate_project_name("CON"));
        assert!(!validate_project_name("com1.txt"));
        assert!(!validate_project_name("name."));
        assert!(!validate_project_name("a:b"));
    }

    #[test]
    fn validate_name_rejects_transforms_and_reserved() {
        assert!(!validate_project_name(" foo"));
        assert!(!validate_project_name("foo "));
        assert!(!validate_project_name("CON"));
        assert!(!validate_project_name("com1.txt"));
        assert!(!validate_project_name(&"a".repeat(101)));
        assert!(validate_project_name("my-project"));
    }

    #[test]
    fn cargo_name_sanitized() {
        assert_eq!(cargo_package_name("My Project"), "my-project");
        assert_eq!(cargo_package_name("123abc"), "project-123abc");
        assert_eq!(cargo_package_name("プロジェクト"), "project");
    }

    #[test]
    fn create_empty_and_rust() {
        let base = temp_dir("empty-rust");
        let created = create_project(&base, "empty-proj", ProjectTemplate::Empty).unwrap();
        assert!(created.root.is_dir());
        assert!(created.open_file.is_none());
        assert_eq!(std::fs::read_dir(&created.root).unwrap().count(), 0);

        let created = create_project(&base, "rust-proj", ProjectTemplate::Rust).unwrap();
        let cargo = std::fs::read_to_string(created.root.join("Cargo.toml")).unwrap();
        assert!(cargo.contains("name = \"rust-proj\""));
        assert!(created.root.join("src/main.rs").is_file());
        assert!(created.root.join(".gitignore").is_file());
        assert_eq!(
            created.open_file.as_deref(),
            Some(created.root.join("README.md").as_path())
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn create_git_template() {
        let base = temp_dir("git");
        let created = create_project(&base, "git-proj", ProjectTemplate::Git).unwrap();
        assert!(created.root.join("README.md").is_file());
        assert!(created.root.join(".gitignore").is_file());
        // gitが使える環境ではリポジトリになっている
        if created.warning.is_none() {
            assert!(created.root.join(".git").is_dir());
            assert_eq!(
                git::repo_root_for(&created.root.join("README.md")).as_deref(),
                Some(created.root.as_path())
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn existing_not_empty_is_rejected_without_overwrite() {
        let base = temp_dir("exists");
        let existing = base.join("taken");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("keep.txt"), "keep").unwrap();
        let result = create_project(&base, "taken", ProjectTemplate::Rust);
        assert!(matches!(result, Err(CreateError::ExistsNotEmpty)));
        // 既存ファイルはそのまま、テンプレートは書かれていない
        assert_eq!(
            std::fs::read_to_string(existing.join("keep.txt")).unwrap(),
            "keep"
        );
        assert!(!existing.join("Cargo.toml").exists());

        // 空フォルダなら作成できる
        std::fs::create_dir_all(base.join("vacant")).unwrap();
        let created = create_project(&base, "vacant", ProjectTemplate::Empty).unwrap();
        assert!(created.root.is_dir());

        // 同名ファイルがある場合はエラー
        std::fs::write(base.join("afile"), "x").unwrap();
        let result = create_project(&base, "afile", ProjectTemplate::Empty);
        assert!(matches!(result, Err(CreateError::ExistsFile)));
        let _ = std::fs::remove_dir_all(&base);
    }
}
