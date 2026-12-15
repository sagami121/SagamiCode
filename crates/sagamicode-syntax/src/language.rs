//! 対応言語と、拡張子・パスからの言語判定。

use std::path::Path;

/// ハイライト対象の言語。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Language {
    Rust,
    Toml,
    Json,
    Markdown,
    Python,
    JavaScript,
    TypeScript,
    C,
    Cpp,
    Html,
    Css,
    Yaml,
    /// sh / bash / zsh など POSIX 系シェル。
    Shell,
    /// PowerShell（.ps1 / .psm1）。
    PowerShell,
    /// Windows バッチ（.bat / .cmd）。
    Batch,
    Lua,
    /// ハイライトなし（行全体が Plain）。
    PlainText,
}

impl Language {
    /// 全言語の一覧（PlainText を除く）。
    pub const ALL: &'static [Language] = &[
        Language::Rust,
        Language::Toml,
        Language::Json,
        Language::Markdown,
        Language::Python,
        Language::JavaScript,
        Language::TypeScript,
        Language::C,
        Language::Cpp,
        Language::Html,
        Language::Css,
        Language::Yaml,
        Language::Shell,
        Language::PowerShell,
        Language::Batch,
        Language::Lua,
    ];

    /// 表示名。
    pub fn name(self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::Toml => "TOML",
            Language::Json => "JSON",
            Language::Markdown => "Markdown",
            Language::Python => "Python",
            Language::JavaScript => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::C => "C",
            Language::Cpp => "C++",
            Language::Html => "HTML",
            Language::Css => "CSS",
            Language::Yaml => "YAML",
            Language::Shell => "Shell",
            Language::PowerShell => "PowerShell",
            Language::Batch => "Batch",
            Language::Lua => "Lua",
            Language::PlainText => "Plain Text",
        }
    }

    /// 代表的な拡張子（ドットなし・小文字）。
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Language::Rust => &["rs"],
            Language::Toml => &["toml"],
            Language::Json => &["json", "jsonc", "json5"],
            Language::Markdown => &["md", "markdown", "mdx"],
            Language::Python => &["py", "pyi", "pyw"],
            Language::JavaScript => &["js", "mjs", "cjs", "jsx"],
            Language::TypeScript => &["ts", "tsx", "mts", "cts"],
            Language::C => &["c", "h"],
            Language::Cpp => &["cpp", "cxx", "cc", "hpp", "hh", "hxx", "c++", "h++"],
            Language::Html => &["html", "htm", "xhtml"],
            Language::Css => &["css", "scss", "less"],
            Language::Yaml => &["yaml", "yml"],
            Language::Shell => &["sh", "bash", "zsh", "ksh"],
            Language::PowerShell => &["ps1", "psm1", "psd1"],
            Language::Batch => &["bat", "cmd"],
            Language::Lua => &["lua"],
            Language::PlainText => &["txt", "text", "log"],
        }
    }

    /// 拡張子（ドット有無・大文字小文字は不問）から判定する。
    pub fn from_extension(ext: &str) -> Option<Language> {
        language_for_extension(ext)
    }

    /// パス（ファイル名の特殊ケース含む）から判定する。
    pub fn from_path(path: impl AsRef<Path>) -> Option<Language> {
        language_for_path(path)
    }

    /// Markdown のフェンスや HTML の script/style など、
    /// 言語名文字列（```rust や type="text/javascript" の断片）から判定する。
    pub fn from_name(name: &str) -> Option<Language> {
        let n = name.trim().to_ascii_lowercase();
        let n = n.rsplit('/').next().unwrap_or(&n);
        Some(match n {
            "rust" | "rs" => Language::Rust,
            "toml" => Language::Toml,
            "json" | "jsonc" | "json5" => Language::Json,
            "markdown" | "md" => Language::Markdown,
            "python" | "py" => Language::Python,
            "javascript" | "js" | "jsx" | "node" => Language::JavaScript,
            "typescript" | "ts" | "tsx" => Language::TypeScript,
            "c" => Language::C,
            "cpp" | "c++" | "cxx" | "cc" => Language::Cpp,
            "html" | "htm" | "xhtml" => Language::Html,
            "css" | "scss" | "less" => Language::Css,
            "yaml" | "yml" => Language::Yaml,
            "sh" | "bash" | "zsh" | "shell" | "ksh" => Language::Shell,
            "powershell" | "ps1" | "pwsh" => Language::PowerShell,
            "bat" | "batch" | "cmd" => Language::Batch,
            "lua" => Language::Lua,
            "text" | "txt" | "plain" | "plaintext" => Language::PlainText,
            _ => return None,
        })
    }
}

/// 拡張子（ドット有無・大文字小文字は不問）から言語を判定する。
pub fn language_for_extension(ext: &str) -> Option<Language> {
    let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if ext.is_empty() {
        return None;
    }
    Some(match ext.as_str() {
        "rs" => Language::Rust,
        "toml" => Language::Toml,
        "json" | "jsonc" | "json5" => Language::Json,
        "md" | "markdown" | "mdx" | "mkd" => Language::Markdown,
        "py" | "pyi" | "pyw" => Language::Python,
        "js" | "mjs" | "cjs" | "jsx" => Language::JavaScript,
        "ts" | "tsx" | "mts" | "cts" => Language::TypeScript,
        "c" | "h" => Language::C,
        "cpp" | "cxx" | "cc" | "hpp" | "hh" | "hxx" | "c++" | "h++" => Language::Cpp,
        "html" | "htm" | "xhtml" | "shtml" => Language::Html,
        "css" | "scss" | "less" => Language::Css,
        "yaml" | "yml" => Language::Yaml,
        "sh" | "bash" | "zsh" | "ksh" => Language::Shell,
        "ps1" | "psm1" | "psd1" => Language::PowerShell,
        "bat" | "cmd" => Language::Batch,
        "lua" => Language::Lua,
        "txt" | "text" | "log" => Language::PlainText,
        _ => return None,
    })
}

/// パスから言語を判定する。拡張子のほか、よくある特殊ファイル名も見る。
pub fn language_for_path(path: impl AsRef<Path>) -> Option<Language> {
    let path = path.as_ref();
    if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = file_name.to_ascii_lowercase();
        let special = match lower.as_str() {
            ".bashrc" | ".zshrc" | ".bash_profile" | ".profile" | "bashrc" | "zshrc" => {
                Some(Language::Shell)
            }
            "cargo.toml" | "rust-toolchain.toml" => Some(Language::Toml),
            "readme" | "readme.md" | "changelog" | "changelog.md" => Some(Language::Markdown),
            ".gitignore" | ".gitattributes" | ".dockerignore" | "license" | "licence"
            | "copying" => Some(Language::PlainText),
            _ => None,
        };
        if special.is_some() {
            return special;
        }
        // "foo.tar.gz" のような二重拡張子は最後の要素だけでは判定できないので
        // 拡張子なし扱いになる（None）。単一拡張子は通常どおり。
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            return language_for_extension(ext);
        }
        // 拡張子なしでも名前自体が言語名と一致するケース（"Makefile" 等は対象外）。
        return None;
    }
    None
}
