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
use crate::{FocusTarget, NoteApp, Palette, git, icon, icon_colored};
use gpui::{
    Context, IntoElement, MouseButton, ParentElement, Styled, div, prelude::*, px, relative, rgb,
};
use std::io::Write;
use std::path::{Path, PathBuf};

/// プロジェクトの言語テンプレート。
/// 空フォルダも選択肢に含める。Git初期化は別チェックボックスで指定する。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProjectLanguage {
    Empty,
    Rust,
    Python,
    JavaScript,
    TypeScript,
    C,
    Cpp,
    Go,
    Java,
    CSharp,
    HtmlCss,
    Lua,
    Shell,
    PowerShell,
    Batch,
}

impl ProjectLanguage {
    pub const ALL: [ProjectLanguage; 15] = [
        ProjectLanguage::Empty,
        ProjectLanguage::Rust,
        ProjectLanguage::Python,
        ProjectLanguage::JavaScript,
        ProjectLanguage::TypeScript,
        ProjectLanguage::C,
        ProjectLanguage::Cpp,
        ProjectLanguage::Go,
        ProjectLanguage::Java,
        ProjectLanguage::CSharp,
        ProjectLanguage::HtmlCss,
        ProjectLanguage::Lua,
        ProjectLanguage::Shell,
        ProjectLanguage::PowerShell,
        ProjectLanguage::Batch,
    ];

    fn id(self) -> &'static str {
        match self {
            ProjectLanguage::Empty => "project-language-empty",
            ProjectLanguage::Rust => "project-language-rust",
            ProjectLanguage::Python => "project-language-python",
            ProjectLanguage::JavaScript => "project-language-javascript",
            ProjectLanguage::TypeScript => "project-language-typescript",
            ProjectLanguage::C => "project-language-c",
            ProjectLanguage::Cpp => "project-language-cpp",
            ProjectLanguage::Go => "project-language-go",
            ProjectLanguage::Java => "project-language-java",
            ProjectLanguage::CSharp => "project-language-csharp",
            ProjectLanguage::HtmlCss => "project-language-html-css",
            ProjectLanguage::Lua => "project-language-lua",
            ProjectLanguage::Shell => "project-language-shell",
            ProjectLanguage::PowerShell => "project-language-powershell",
            ProjectLanguage::Batch => "project-language-batch",
        }
    }

    /// 表示名。言語名は翻訳せずそのまま出す（空フォルダだけ翻訳キー）。
    fn label(self) -> &'static str {
        match self {
            ProjectLanguage::Empty => t("project.template_empty"),
            ProjectLanguage::Rust => "Rust",
            ProjectLanguage::Python => "Python",
            ProjectLanguage::JavaScript => "JavaScript",
            ProjectLanguage::TypeScript => "TypeScript",
            ProjectLanguage::C => "C",
            ProjectLanguage::Cpp => "C++",
            ProjectLanguage::Go => "Go",
            ProjectLanguage::Java => "Java",
            ProjectLanguage::CSharp => "C#",
            ProjectLanguage::HtmlCss => "HTML / CSS",
            ProjectLanguage::Lua => "Lua",
            ProjectLanguage::Shell => "Shell",
            ProjectLanguage::PowerShell => "PowerShell",
            ProjectLanguage::Batch => "Batch",
        }
    }

    /// 作成される主なファイル（コンボボックスの説明表示用）。
    fn files_desc(self) -> &'static str {
        match self {
            ProjectLanguage::Empty => t("project.template_empty_desc"),
            ProjectLanguage::Rust => "Cargo.toml / src/main.rs",
            ProjectLanguage::Python => "main.py / requirements.txt",
            ProjectLanguage::JavaScript => "package.json / index.js",
            ProjectLanguage::TypeScript => "package.json / tsconfig.json / src/index.ts",
            ProjectLanguage::C => "main.c / CMakeLists.txt",
            ProjectLanguage::Cpp => "main.cpp / CMakeLists.txt",
            ProjectLanguage::Go => "go.mod / main.go",
            ProjectLanguage::Java => "src/Main.java",
            ProjectLanguage::CSharp => "Program.cs / .csproj",
            ProjectLanguage::HtmlCss => "index.html / style.css / script.js",
            ProjectLanguage::Lua => "main.lua",
            ProjectLanguage::Shell => "main.sh",
            ProjectLanguage::PowerShell => "main.ps1",
            ProjectLanguage::Batch => "main.bat",
        }
    }

    /// Tab／↑↓キーでの言語切替。
    pub fn cycled(self, reverse: bool) -> Self {
        let index = Self::ALL.iter().position(|l| *l == self).unwrap_or(0);
        let next = if reverse {
            (index + Self::ALL.len() - 1) % Self::ALL.len()
        } else {
            (index + 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }

    fn gitignore(self) -> &'static str {
        match self {
            ProjectLanguage::Empty => "target/\nnode_modules/\n.DS_Store\n",
            ProjectLanguage::Rust => "/target\n",
            ProjectLanguage::Python => "__pycache__/\n*.py[cod]\n.venv/\n",
            ProjectLanguage::JavaScript => "node_modules/\n",
            ProjectLanguage::TypeScript => "node_modules/\ndist/\n",
            ProjectLanguage::C | ProjectLanguage::Cpp => "build/\n*.o\n*.obj\n*.exe\n*.out\n",
            ProjectLanguage::Go => "*.exe\n*.test\n*.out\n",
            ProjectLanguage::Java => "*.class\nout/\n",
            ProjectLanguage::CSharp => "bin/\nobj/\n",
            ProjectLanguage::HtmlCss => ".DS_Store\n",
            ProjectLanguage::Lua => "luac.out\n",
            ProjectLanguage::Shell | ProjectLanguage::PowerShell | ProjectLanguage::Batch => {
                ".DS_Store\n"
            }
        }
    }
}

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
    language: ProjectLanguage,
    git: bool,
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
        if language == ProjectLanguage::Empty && !git {
            return Ok(None);
        }
        // 言語テンプレートのファイル（相対パス、内容）
        for (relative, content) in template_files(language, name) {
            let path = root.join(&relative);
            if let Some(parent) = path.parent()
                && parent != root
                && !parent.exists()
            {
                std::fs::create_dir_all(parent)
                    .map_err(|e| CreateError::Io(format!("{}: {e}", parent.display())))?;
                created.push(parent.to_path_buf());
            }
            write_tracked(&mut created, path, &content)?;
        }
        write_tracked(&mut created, root.join(".gitignore"), language.gitignore())?;
        write_tracked(&mut created, root.join("README.md"), &format!("# {name}\n"))?;
        Ok(Some(root.join("README.md")))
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
    if git && let Err(error) = git::init_repo(&root) {
        warning = Some(tf("project.git_init_failed", &[("error", &error)]));
    }

    Ok(CreatedProject {
        root,
        open_file,
        warning,
    })
}

/// 言語テンプレートで作成するファイル一覧（相対パスと内容）。
/// ビルドツールが無くてもファイル作成だけで完結する最小構成。
fn template_files(language: ProjectLanguage, name: &str) -> Vec<(PathBuf, String)> {
    let package = cargo_package_name(name);
    let file = |path: &str, content: String| (PathBuf::from(path), content);
    match language {
        ProjectLanguage::Empty => Vec::new(),
        ProjectLanguage::Rust => vec![
            file(
                "Cargo.toml",
                format!(
                    "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n"
                ),
            ),
            file(
                "src/main.rs",
                "fn main() {\n    println!(\"Hello, world!\");\n}\n".to_string(),
            ),
        ],
        ProjectLanguage::Python => vec![
            file(
                "main.py",
                "def main() -> None:\n    print(\"Hello, world!\")\n\n\nif __name__ == \"__main__\":\n    main()\n"
                    .to_string(),
            ),
            file("requirements.txt", String::new()),
        ],
        ProjectLanguage::JavaScript => vec![
            file(
                "package.json",
                format!(
                    "{{\n  \"name\": \"{package}\",\n  \"version\": \"0.1.0\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"scripts\": {{\n    \"start\": \"node index.js\"\n  }}\n}}\n"
                ),
            ),
            file(
                "index.js",
                "console.log(\"Hello, world!\");\n".to_string(),
            ),
        ],
        ProjectLanguage::TypeScript => vec![
            file(
                "package.json",
                format!(
                    "{{\n  \"name\": \"{package}\",\n  \"version\": \"0.1.0\",\n  \"private\": true,\n  \"scripts\": {{\n    \"build\": \"tsc\",\n    \"start\": \"node dist/index.js\"\n  }},\n  \"devDependencies\": {{\n    \"typescript\": \"^5.0.0\"\n  }}\n}}\n"
                ),
            ),
            file(
                "tsconfig.json",
                "{\n  \"compilerOptions\": {\n    \"target\": \"ES2022\",\n    \"module\": \"commonjs\",\n    \"outDir\": \"dist\",\n    \"rootDir\": \"src\",\n    \"strict\": true\n  },\n  \"include\": [\"src\"]\n}\n"
                    .to_string(),
            ),
            file(
                "src/index.ts",
                "console.log(\"Hello, world!\");\n".to_string(),
            ),
        ],
        ProjectLanguage::C => vec![
            file(
                "main.c",
                "#include <stdio.h>\n\nint main(void) {\n    printf(\"Hello, world!\\n\");\n    return 0;\n}\n"
                    .to_string(),
            ),
            file(
                "CMakeLists.txt",
                format!(
                    "cmake_minimum_required(VERSION 3.16)\nproject({package} C)\n\nset(CMAKE_C_STANDARD 11)\n\nadd_executable({package} main.c)\n"
                ),
            ),
        ],
        ProjectLanguage::Cpp => vec![
            file(
                "main.cpp",
                "#include <iostream>\n\nint main() {\n    std::cout << \"Hello, world!\" << std::endl;\n    return 0;\n}\n"
                    .to_string(),
            ),
            file(
                "CMakeLists.txt",
                format!(
                    "cmake_minimum_required(VERSION 3.16)\nproject({package} CXX)\n\nset(CMAKE_CXX_STANDARD 17)\nset(CMAKE_CXX_STANDARD_REQUIRED ON)\n\nadd_executable({package} main.cpp)\n"
                ),
            ),
        ],
        ProjectLanguage::Go => vec![
            file(
                "go.mod",
                format!("module {package}\n\ngo 1.22\n"),
            ),
            file(
                "main.go",
                "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tfmt.Println(\"Hello, world!\")\n}\n"
                    .to_string(),
            ),
        ],
        ProjectLanguage::Java => vec![file(
            "src/Main.java",
            "public class Main {\n    public static void main(String[] args) {\n        System.out.println(\"Hello, world!\");\n    }\n}\n"
                .to_string(),
        )],
        ProjectLanguage::CSharp => vec![
            file(
                &format!("{package}.csproj"),
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n\n  <PropertyGroup>\n    <OutputType>Exe</OutputType>\n    <TargetFramework>net8.0</TargetFramework>\n    <ImplicitUsings>enable</ImplicitUsings>\n    <Nullable>enable</Nullable>\n  </PropertyGroup>\n\n</Project>\n"
                    .to_string(),
            ),
            file(
                "Program.cs",
                "Console.WriteLine(\"Hello, world!\");\n".to_string(),
            ),
        ],
        ProjectLanguage::HtmlCss => vec![
            file(
                "index.html",
                format!(
                    "<!DOCTYPE html>\n<html lang=\"ja\">\n<head>\n  <meta charset=\"UTF-8\">\n  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n  <title>{name}</title>\n  <link rel=\"stylesheet\" href=\"style.css\">\n</head>\n<body>\n  <h1>Hello, world!</h1>\n  <script src=\"script.js\"></script>\n</body>\n</html>\n"
                ),
            ),
            file(
                "style.css",
                "body {\n  font-family: sans-serif;\n  margin: 2rem;\n}\n".to_string(),
            ),
            file(
                "script.js",
                "console.log(\"Hello, world!\");\n".to_string(),
            ),
        ],
        ProjectLanguage::Lua => vec![file(
            "main.lua",
            "print(\"Hello, world!\")\n".to_string(),
        )],
        ProjectLanguage::Shell => vec![file(
            "main.sh",
            "#!/usr/bin/env bash\nset -euo pipefail\n\necho \"Hello, world!\"\n".to_string(),
        )],
        ProjectLanguage::PowerShell => vec![file(
            "main.ps1",
            "Write-Host \"Hello, world!\"\n".to_string(),
        )],
        ProjectLanguage::Batch => vec![file(
            "main.bat",
            "@echo off\necho Hello, world!\n".to_string(),
        )],
    }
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
                        .child(language.label()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(language.files_desc()),
                ),
        );
    }
    let language_combo = div()
        .relative()
        .child(
            div()
                .id("new-project-language")
                .tooltip(text_tooltip(selected.files_desc(), palette))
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
                        .child(selected.label()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(rgb(palette.muted))
                        .child(selected.files_desc()),
                )
                .child(icon("chevron_down", light, 16.0)),
        )
        .when(menu_open, |el| el.child(language_menu));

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
        let created = create_project(&base, "empty-proj", ProjectLanguage::Empty, false).unwrap();
        assert!(created.root.is_dir());
        assert!(created.open_file.is_none());
        assert_eq!(std::fs::read_dir(&created.root).unwrap().count(), 0);

        let created = create_project(&base, "rust-proj", ProjectLanguage::Rust, false).unwrap();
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
        let created = create_project(&base, "git-proj", ProjectLanguage::Empty, true).unwrap();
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
        let result = create_project(&base, "taken", ProjectLanguage::Rust, false);
        assert!(matches!(result, Err(CreateError::ExistsNotEmpty)));
        // 既存ファイルはそのまま、テンプレートは書かれていない
        assert_eq!(
            std::fs::read_to_string(existing.join("keep.txt")).unwrap(),
            "keep"
        );
        assert!(!existing.join("Cargo.toml").exists());

        // 空フォルダなら作成できる
        std::fs::create_dir_all(base.join("vacant")).unwrap();
        let created = create_project(&base, "vacant", ProjectLanguage::Empty, false).unwrap();
        assert!(created.root.is_dir());

        // 同名ファイルがある場合はエラー
        std::fs::write(base.join("afile"), "x").unwrap();
        let result = create_project(&base, "afile", ProjectLanguage::Empty, false);
        assert!(matches!(result, Err(CreateError::ExistsFile)));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn create_each_language_template() {
        let base = temp_dir("languages");
        // (言語, 期待ファイル)
        let cases: &[(ProjectLanguage, &[&str])] = &[
            (ProjectLanguage::Python, &["main.py", "requirements.txt"]),
            (ProjectLanguage::JavaScript, &["package.json", "index.js"]),
            (
                ProjectLanguage::TypeScript,
                &["package.json", "tsconfig.json", "src/index.ts"],
            ),
            (ProjectLanguage::C, &["main.c", "CMakeLists.txt"]),
            (ProjectLanguage::Cpp, &["main.cpp", "CMakeLists.txt"]),
            (ProjectLanguage::Go, &["go.mod", "main.go"]),
            (ProjectLanguage::Java, &["src/Main.java"]),
            (ProjectLanguage::CSharp, &["Program.cs"]),
            (
                ProjectLanguage::HtmlCss,
                &["index.html", "style.css", "script.js"],
            ),
            (ProjectLanguage::Lua, &["main.lua"]),
            (ProjectLanguage::Shell, &["main.sh"]),
            (ProjectLanguage::PowerShell, &["main.ps1"]),
            (ProjectLanguage::Batch, &["main.bat"]),
        ];
        for (index, (language, files)) in cases.iter().enumerate() {
            let name = format!("lang-{index}");
            let created = create_project(&base, &name, *language, false).unwrap();
            for file in *files {
                assert!(created.root.join(file).is_file(), "{name}: {file} が無い");
            }
            assert!(created.root.join("README.md").is_file());
            assert!(created.root.join(".gitignore").is_file());
            assert!(!created.root.join(".git").exists());
        }
        // C#のcsprojはパッケージ名
        assert!(base.join("lang-7/lang-7.csproj").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn create_language_with_git() {
        let base = temp_dir("lang-git");
        // Rust+Git相当
        let created = create_project(&base, "rust-git-proj", ProjectLanguage::Rust, true).unwrap();
        assert!(created.root.join("Cargo.toml").is_file());
        assert!(created.root.join("src/main.rs").is_file());
        if created.warning.is_none() {
            assert!(created.root.join(".git").is_dir());
        }
        // Python+Git
        let created = create_project(&base, "py-git-proj", ProjectLanguage::Python, true).unwrap();
        assert!(created.root.join("main.py").is_file());
        let gitignore = std::fs::read_to_string(created.root.join(".gitignore")).unwrap();
        assert!(gitignore.contains("__pycache__"));
        if created.warning.is_none() {
            assert!(created.root.join(".git").is_dir());
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
