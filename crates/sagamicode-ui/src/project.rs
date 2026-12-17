//! 「新しいプロジェクトを作成」ダイアログ。
//!
//! 名前＋場所（親フォルダ）＋言語テンプレート（`sagamicode-templates`）
//! ＋Gitチェックを選んでフォルダを作り、エクスプローラーのルートを
//! そこに設定して README 等を開く。
//! 既存フォルダが空でない場合は上書きせず警告する。

use crate::anim;
#[cfg(windows)]
use crate::file_dialog;
use crate::tooltip::text_tooltip;
use crate::translations::{t, tf};
use crate::{FocusTarget, NoteApp, Palette, git, icon, icon_colored};
use gpui::{
    Context, IntoElement, MouseButton, ParentElement, Styled, deferred, div, prelude::*, px,
    relative, rgb,
};
use sagamicode_templates::{CreateError, ProjectLanguage, validate_project_name};
use std::path::PathBuf;

/// ダイアログの状態。
pub struct NewProjectState {
    pub name: String,
    /// プロジェクトフォルダを作る親フォルダ。
    pub location: PathBuf,
    pub language: ProjectLanguage,
    /// Gitリポジトリも作成するか。
    pub git: bool,
    /// 言語コンボボックスが開いているか。
    pub language_menu_open: bool,
    /// ダイアログ内に出すエラー（翻訳済み文字列）。
    pub error: Option<String>,
    /// 作成処理（git init等）をバックグラウンド実行中か。
    pub creating: bool,
}

/// 作成結果（git init の警告付き）。
pub struct CreatedProject {
    pub root: PathBuf,
    /// 作成後に開くファイル（README等）。
    pub open_file: Option<PathBuf>,
    /// git init 失敗などの警告（プロジェクト自体は作成済み）。
    pub warning: Option<String>,
}

fn create_error_message(error: &CreateError) -> String {
    match error {
        CreateError::InvalidName => t("project.error_invalid_name").to_string(),
        CreateError::PathTooLong => t("project.error_path_too_long").to_string(),
        CreateError::ParentMissing => t("project.error_parent_missing").to_string(),
        CreateError::ExistsNotEmpty => t("project.error_exists_not_empty").to_string(),
        CreateError::ExistsFile => t("project.error_exists_file").to_string(),
        CreateError::Io(error) => tf("project.error_create_failed", &[("error", error)]),
    }
}

/// 言語の表示名。言語名は翻訳せずそのまま出し、空フォルダだけ翻訳する。
fn language_label(language: ProjectLanguage) -> &'static str {
    language
        .name()
        .unwrap_or_else(|| t("project.template_empty"))
}

/// 作成される主なファイルの説明。空フォルダだけ翻訳する。
fn language_files_desc(language: ProjectLanguage) -> &'static str {
    language
        .files_desc()
        .unwrap_or_else(|| t("project.template_empty_desc"))
}

/// テンプレートでプロジェクトを作成し、指定があれば git init も行う。
/// git init の失敗は警告として返す（プロジェクト自体は作成済み）。
fn create_project(
    location: &std::path::Path,
    name: &str,
    language: ProjectLanguage,
    git: bool,
) -> Result<CreatedProject, CreateError> {
    let created = sagamicode_templates::create_project(location, name, language, git)?;
    let mut warning = None;
    if git && let Err(error) = git::init_repo(&created.root) {
        warning = Some(tf("project.git_init_failed", &[("error", &error)]));
    }
    Ok(CreatedProject {
        root: created.root,
        open_file: created.open_file,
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
            language: ProjectLanguage::Empty,
            git: false,
            language_menu_open: false,
            error: None,
            creating: false,
        });
        self.open_menu = None;
        self.show_recent = false;
        self.focus_field_end(FocusTarget::NewProject);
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

    /// Escキー: コンボボックスが開いていれば閉じるだけ、そうでなければダイアログを閉じる。
    pub(crate) fn new_project_escape(&mut self) {
        if let Some(state) = &mut self.new_project
            && state.language_menu_open
        {
            state.language_menu_open = false;
            return;
        }
        self.close_new_project_dialog();
    }

    /// Enterキー: コンボボックスが開いていれば選択確定、そうでなければ作成。
    pub(crate) fn new_project_enter(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.new_project
            && state.language_menu_open
        {
            state.language_menu_open = false;
            return;
        }
        self.confirm_new_project(cx);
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
                if let Ok(Ok(Some(paths))) = receiver.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(state) = &mut this.new_project {
                            state.location = path;
                            state.error = None;
                        }
                        this.target = FocusTarget::NewProject;
                        cx.notify();
                    });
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
        let language = state.language;
        let git = state.git;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { create_project(&location, &name, language, git) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(created) => {
                        let project_name = created
                            .root
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        // close_new_project_dialog は作成中だと閉じないため、
                        // 完了したここで先に creating を落とす
                        if let Some(state) = &mut this.new_project {
                            state.creating = false;
                        }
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
                            state.error = Some(create_error_message(&error));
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
    let selected = state.language;
    let git_checked = state.git;
    let menu_open = state.language_menu_open;

    // 言語コンボボックス（ボタン＋ドロップダウン）
    let mut language_menu = div()
        .id("new-project-language-menu")
        .absolute()
        .top(px(36.0))
        .left_0()
        .right_0()
        .max_h(px(280.0))
        .overflow_y_scroll()
        .overflow_x_hidden()
        .p_1()
        .rounded_lg()
        .bg(rgb(palette.menu))
        .border_1()
        .border_color(rgb(palette.border))
        .shadow_lg()
        .flex()
        .flex_col()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    for language in ProjectLanguage::ALL {
        let is_selected = language == selected;
        language_menu = language_menu.child(
            div()
                .id(language.id())
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(app.hover_bg(
                    language.id(),
                    is_selected.then_some(palette.selection),
                    palette.hover,
                ))
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_hover(language.id(), *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(state) = &mut this.new_project
                            && !state.creating
                        {
                            state.language = language;
                            state.language_menu_open = false;
                        }
                        this.target = FocusTarget::NewProject;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(16.0))
                        .flex_shrink_0()
                        .when(is_selected, |el| el.child(icon("check", light, 14.0))),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(rgb(palette.text))
                        .child(language_label(language)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(language_files_desc(language)),
                ),
        );
    }
    let language_combo = div()
        .relative()
        .child(
            div()
                .id("new-project-language")
                .h(px(32.0))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(if menu_open {
                    palette.accent
                } else {
                    palette.border
                }))
                .bg(rgb(palette.input))
                .overflow_hidden()
                .cursor_pointer()
                .active(|s| s.opacity(0.85))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_hover("new-project-language", *hovered);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(state) = &mut this.new_project
                            && !state.creating
                        {
                            state.language_menu_open = !state.language_menu_open;
                        }
                        this.target = FocusTarget::NewProject;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(rgb(palette.text))
                        .child(language_label(selected)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(language_files_desc(selected)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .child(icon("chevron_down", light, 16.0)),
                ),
        )
        // deferred: 後続の兄弟（Gitチェック・ボタン）より後に描画して最前面に出す。
        // absoluteだけでは描画順がツリー順のままで、下部要素が上に重なって透けて見える。
        .when(menu_open, |el| el.child(deferred(language_menu)));

    // Gitリポジトリも作成するチェックボックス
    let git_checkbox = div()
        .id("new-project-git")
        .tooltip(text_tooltip(t("project.git_create_desc"), palette))
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .active(|s| s.opacity(0.85))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if let Some(state) = &mut this.new_project
                    && !state.creating
                {
                    state.git = !state.git;
                    state.language_menu_open = false;
                }
                this.target = FocusTarget::NewProject;
                cx.notify();
            }),
        )
        .child(
            div()
                .w(px(18.0))
                .h(px(18.0))
                .flex_shrink_0()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if git_checked {
                    palette.button
                } else {
                    palette.border
                }))
                .bg(rgb(if git_checked {
                    palette.button
                } else {
                    palette.surface
                }))
                .flex()
                .items_center()
                .justify_center()
                .when(git_checked, |el| {
                    el.child(icon_colored("check", 0xffffff, 14.0))
                }),
        )
        .child(icon("branch", light, 16.0))
        .child(
            div()
                .text_sm()
                .text_color(rgb(palette.text))
                .child(t("project.git_create")),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(rgb(palette.muted))
                .child(t("project.git_create_desc")),
        );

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
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if let Some(state) = &mut this.new_project
                    && state.language_menu_open
                {
                    state.language_menu_open = false;
                    cx.notify();
                }
            }),
        )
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
                        .child(crate::line_input::render_line_input(
                            app,
                            FocusTarget::NewProject,
                            &name,
                            Some(t("project.name_placeholder")),
                            palette,
                            cx,
                        )),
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
        // 言語＋Git
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(t("project.language")),
                )
                .child(language_combo)
                .child(git_checkbox),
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
                palette.button
            } else {
                palette.hover
            }),
            if primary {
                palette.button_hover
            } else {
                anim::blend_rgb(palette.hover, palette.text, 0.14)
            },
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
