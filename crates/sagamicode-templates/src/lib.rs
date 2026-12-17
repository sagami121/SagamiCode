//! 各言語のプロジェクト雛形（テンプレート）。
//!
//! 新規プロジェクト作成で使う言語一覧・雛形ファイル内容・
//! .gitignore・README生成と、フォルダへの書き出しを提供する。
//! 外部クレート依存なし（std のみ）。表示名の翻訳や `git init` は
//! 呼び出し側（UI）が行う。
//!
//! # 使い方
//!
//! ```
//! use sagamicode_templates::{create_project, ProjectLanguage};
//!
//! let base = std::env::temp_dir().join("sagamicode-templates-doctest");
//! let _ = std::fs::remove_dir_all(&base);
//! std::fs::create_dir_all(&base).unwrap();
//! let created = create_project(&base, "my-project", ProjectLanguage::Rust, true).unwrap();
//! assert!(created.root.join("Cargo.toml").is_file());
//! assert!(created.root.join("README.md").is_file());
//! let _ = std::fs::remove_dir_all(&base);
//! ```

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

    pub fn id(self) -> &'static str {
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

    /// 言語名（翻訳しない）。空フォルダは表示名が無いので `None`
    /// （呼び出し側で翻訳する）。
    pub fn name(self) -> Option<&'static str> {
        match self {
            ProjectLanguage::Empty => None,
            ProjectLanguage::Rust => Some("Rust"),
            ProjectLanguage::Python => Some("Python"),
            ProjectLanguage::JavaScript => Some("JavaScript"),
            ProjectLanguage::TypeScript => Some("TypeScript"),
            ProjectLanguage::C => Some("C"),
            ProjectLanguage::Cpp => Some("C++"),
            ProjectLanguage::Go => Some("Go"),
            ProjectLanguage::Java => Some("Java"),
            ProjectLanguage::CSharp => Some("C#"),
            ProjectLanguage::HtmlCss => Some("HTML / CSS"),
            ProjectLanguage::Lua => Some("Lua"),
            ProjectLanguage::Shell => Some("Shell"),
            ProjectLanguage::PowerShell => Some("PowerShell"),
            ProjectLanguage::Batch => Some("Batch"),
        }
    }

    /// 作成される主なファイル（説明表示用）。
    /// 空フォルダは説明が無いので `None`（呼び出し側で翻訳する）。
    pub fn files_desc(self) -> Option<&'static str> {
        match self {
            ProjectLanguage::Empty => None,
            ProjectLanguage::Rust => Some("Cargo.toml / src/main.rs"),
            ProjectLanguage::Python => Some("main.py / requirements.txt"),
            ProjectLanguage::JavaScript => Some("package.json / index.js"),
            ProjectLanguage::TypeScript => Some("package.json / tsconfig.json / src/index.ts"),
            ProjectLanguage::C => Some("main.c / CMakeLists.txt"),
            ProjectLanguage::Cpp => Some("main.cpp / CMakeLists.txt"),
            ProjectLanguage::Go => Some("go.mod / main.go"),
            ProjectLanguage::Java => Some("src/Main.java"),
            ProjectLanguage::CSharp => Some("Program.cs / .csproj"),
            ProjectLanguage::HtmlCss => Some("index.html / style.css / script.js"),
            ProjectLanguage::Lua => Some("main.lua"),
            ProjectLanguage::Shell => Some("main.sh"),
            ProjectLanguage::PowerShell => Some("main.ps1"),
            ProjectLanguage::Batch => Some("main.bat"),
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

    pub fn gitignore(self) -> &'static str {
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

/// 作成結果。
#[derive(Debug)]
pub struct CreatedProject {
    pub root: PathBuf,
    /// 作成後に開くファイル（README等）。
    pub open_file: Option<PathBuf>,
}

#[derive(Debug)]
pub enum CreateError {
    InvalidName,
    PathTooLong,
    ParentMissing,
    ExistsNotEmpty,
    ExistsFile,
    Io(String),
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

/// パッケージ名として使える形に寄せる（Cargo / npm / CMake / go.mod 等で共用）。
pub fn package_name(name: &str) -> String {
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

/// テンプレートに従ってプロジェクトフォルダとファイルを作成する。
///
/// 既存フォルダが空でない場合は何も書かずに `ExistsNotEmpty` を返す。
/// 途中で失敗したら作成したものだけを後始末し、再試行できる状態に戻す。
/// `git` は「Gitリポジトリも作成する予定か」で、空フォルダでも
/// README.md / .gitignore を作るかの判定にだけ使う。
/// `git init` 自体は呼び出し側で行う。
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

    Ok(CreatedProject { root, open_file })
}

/// 言語テンプレートで作成するファイル一覧（相対パスと内容）。
/// ビルドツールが無くてもファイル作成だけで完結する最小構成。
pub fn template_files(language: ProjectLanguage, name: &str) -> Vec<(PathBuf, String)> {
    let package = package_name(name);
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

impl ProjectLanguage {
    /// この言語のテンプレートファイル一覧（相対パスと内容）。
    pub fn template_files(self, name: &str) -> Vec<(PathBuf, String)> {
        template_files(self, name)
    }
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
        assert_eq!(package_name("My Project"), "my-project");
        assert_eq!(package_name("123abc"), "project-123abc");
        assert_eq!(package_name("プロジェクト"), "project");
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
        // git init 自体は呼び出し側の仕事なので、ここでは .git は無い
        assert!(!created.root.join(".git").exists());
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
        // Python+Git
        let created = create_project(&base, "py-git-proj", ProjectLanguage::Python, true).unwrap();
        assert!(created.root.join("main.py").is_file());
        let gitignore = std::fs::read_to_string(created.root.join(".gitignore")).unwrap();
        assert!(gitignore.contains("__pycache__"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
