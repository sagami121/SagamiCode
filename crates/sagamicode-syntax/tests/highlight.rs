//! sagamicode-syntax の公開 API テスト。

use sagamicode_syntax::{
    Highlighter, Language, State, Token, TokenKind, highlight_line, highlight_lines,
    highlight_text, language_for_extension, language_for_path,
};

/// トークン列が行全体を隙間なく覆うことを確認し、(種別, テキスト) 列を返す。
fn kinds<'a>(lang: Language, line: &'a str) -> Vec<(TokenKind, &'a str)> {
    let (tokens, _) = highlight_line(lang, line, &State::normal());
    assert_cover(line, &tokens);
    tokens.iter().map(|t| (t.kind, t.text(line))).collect()
}

fn assert_cover(line: &str, tokens: &[Token]) {
    let mut pos = 0;
    for t in tokens {
        assert_eq!(t.range.start, pos, "gap/overlap in {line:?}: {tokens:?}");
        assert!(t.range.end > t.range.start, "empty token in {line:?}");
        assert!(line.is_char_boundary(t.range.start));
        assert!(line.is_char_boundary(t.range.end));
        pos = t.range.end;
    }
    assert_eq!(pos, line.len(), "tokens do not cover {line:?}: {tokens:?}");
}

fn has(lang: Language, line: &str, kind: TokenKind, text: &str) {
    let ks = kinds(lang, line);
    assert!(
        ks.contains(&(kind, text)),
        "{lang:?} {line:?}: expected ({kind:?}, {text:?}) in {ks:?}"
    );
}

/// 状態を引き継いで複数行を処理し、行ごとの (種別, テキスト) 列と最終状態を返す。
fn kinds_lines<'a>(lang: Language, lines: &[&'a str]) -> (Vec<Vec<(TokenKind, &'a str)>>, State) {
    let mut state = State::normal();
    let mut out = Vec::new();
    for line in lines {
        let (tokens, next) = highlight_line(lang, line, &state);
        assert_cover(line, &tokens);
        out.push(tokens.iter().map(|t| (t.kind, t.text(line))).collect());
        state = next;
    }
    (out, state)
}

// ---------------------------------------------------------------------------
// 言語判定
// ---------------------------------------------------------------------------

#[test]
fn language_detection() {
    assert_eq!(language_for_path("src/main.rs"), Some(Language::Rust));
    assert_eq!(language_for_path("Cargo.toml"), Some(Language::Toml));
    assert_eq!(language_for_path("data.JSON"), Some(Language::Json));
    assert_eq!(language_for_path("README.md"), Some(Language::Markdown));
    assert_eq!(language_for_path("app.py"), Some(Language::Python));
    assert_eq!(language_for_path("index.jsx"), Some(Language::JavaScript));
    assert_eq!(language_for_path("main.tsx"), Some(Language::TypeScript));
    assert_eq!(language_for_path("main.c"), Some(Language::C));
    assert_eq!(language_for_path("main.hpp"), Some(Language::Cpp));
    assert_eq!(language_for_path("index.html"), Some(Language::Html));
    assert_eq!(language_for_path("style.scss"), Some(Language::Css));
    assert_eq!(language_for_path("config.yml"), Some(Language::Yaml));
    assert_eq!(language_for_path("run.sh"), Some(Language::Shell));
    assert_eq!(language_for_path("run.ps1"), Some(Language::PowerShell));
    assert_eq!(language_for_path("run.bat"), Some(Language::Batch));
    assert_eq!(language_for_path("run.cmd"), Some(Language::Batch));
    assert_eq!(language_for_path("init.lua"), Some(Language::Lua));
    assert_eq!(language_for_path(".bashrc"), Some(Language::Shell));
    assert_eq!(language_for_path("unknown.xyz"), None);
    assert_eq!(language_for_path("noext"), None);

    assert_eq!(language_for_extension("rs"), Some(Language::Rust));
    assert_eq!(language_for_extension(".RS"), Some(Language::Rust));
    assert_eq!(language_for_extension(""), None);
    assert_eq!(Language::from_name("c++"), Some(Language::Cpp));
    assert_eq!(Language::from_name("bash"), Some(Language::Shell));
}

// ---------------------------------------------------------------------------
// 各言語
// ---------------------------------------------------------------------------

#[test]
fn rust_basic() {
    let line = "pub fn main() { let x: i32 = 42; }";
    has(Language::Rust, line, TokenKind::Keyword, "pub");
    has(Language::Rust, line, TokenKind::Keyword, "fn");
    has(Language::Rust, line, TokenKind::Function, "main");
    has(Language::Rust, line, TokenKind::Type, "i32");
    has(Language::Rust, line, TokenKind::Number, "42");

    has(
        Language::Rust,
        "#[derive(Debug, Clone)]",
        TokenKind::Attribute,
        "#[derive(Debug, Clone)]",
    );
    has(
        Language::Rust,
        "println!(\"hello\"); // コメント",
        TokenKind::Macro,
        "println",
    );
    has(
        Language::Rust,
        "println!(\"hello\"); // コメント",
        TokenKind::String,
        "\"hello\"",
    );
    has(
        Language::Rust,
        "println!(\"hello\"); // コメント",
        TokenKind::Comment,
        "// コメント",
    );
    has(
        Language::Rust,
        "let s = r#\"raw \" string\"#;",
        TokenKind::String,
        "r#\"raw \" string\"#",
    );
    has(
        Language::Rust,
        "fn f<'a>(x: &'a str) -> Vec<String> { todo!() }",
        TokenKind::Type,
        "'a",
    );
    has(
        Language::Rust,
        "fn f<'a>(x: &'a str) -> Vec<String> { todo!() }",
        TokenKind::Type,
        "Vec",
    );
    has(
        Language::Rust,
        "let c = 'あ'; const MAX_SIZE: usize = 0xFF;",
        TokenKind::String,
        "'あ'",
    );
    has(
        Language::Rust,
        "let c = 'あ'; const MAX_SIZE: usize = 0xFF;",
        TokenKind::Constant,
        "MAX_SIZE",
    );
    has(
        Language::Rust,
        "let c = 'あ'; const MAX_SIZE: usize = 0xFF;",
        TokenKind::Number,
        "0xFF",
    );
    // 範囲演算子を数値に含めない
    has(Language::Rust, "for i in 0..10 {}", TokenKind::Number, "0");
    has(
        Language::Rust,
        "for i in 0..10 {}",
        TokenKind::Operator,
        "..",
    );
    // 構造体フィールドのキー
    has(Language::Rust, "Point { x: 1, y: 2 }", TokenKind::Key, "x");
}

#[test]
fn toml_basic() {
    has(Language::Toml, "[package]", TokenKind::Key, "package");
    has(
        Language::Toml,
        "name = \"sagamicode-syntax\" # 名前",
        TokenKind::Key,
        "name",
    );
    has(
        Language::Toml,
        "name = \"sagamicode-syntax\" # 名前",
        TokenKind::String,
        "\"sagamicode-syntax\"",
    );
    has(
        Language::Toml,
        "name = \"sagamicode-syntax\" # 名前",
        TokenKind::Comment,
        "# 名前",
    );
    has(
        Language::Toml,
        "version = 1_000",
        TokenKind::Number,
        "1_000",
    );
    has(Language::Toml, "enabled = true", TokenKind::Keyword, "true");
    has(
        Language::Toml,
        "date = 1979-05-27T07:32:00Z",
        TokenKind::Number,
        "1979-05-27T07:32:00Z",
    );
    has(
        Language::Toml,
        "point = { x = 1, y = 2 }",
        TokenKind::Key,
        "x",
    );
    has(Language::Toml, "[[bin]]", TokenKind::Key, "bin");
    has(
        Language::Toml,
        "deps.serde.version = \"1.0\"",
        TokenKind::Key,
        "serde",
    );
}

#[test]
fn json_basic() {
    let line = r#"{"name": "Mi", "age": 20, "ok": true, "x": null}"#;
    has(Language::Json, line, TokenKind::Key, "\"name\"");
    has(Language::Json, line, TokenKind::String, "\"Mi\"");
    has(Language::Json, line, TokenKind::Number, "20");
    has(Language::Json, line, TokenKind::Keyword, "true");
    has(Language::Json, line, TokenKind::Keyword, "null");
    has(
        Language::Json,
        "  \"a\": -1.5e10,",
        TokenKind::Number,
        "-1.5e10",
    );
}

#[test]
fn markdown_basic() {
    has(
        Language::Markdown,
        "# 見出し",
        TokenKind::Heading,
        " 見出し",
    );
    has(
        Language::Markdown,
        "これは **太字** と *斜体* と `code` です",
        TokenKind::Emphasis,
        "**太字**",
    );
    has(
        Language::Markdown,
        "これは **太字** と *斜体* と `code` です",
        TokenKind::Emphasis,
        "*斜体*",
    );
    has(
        Language::Markdown,
        "これは **太字** と *斜体* と `code` です",
        TokenKind::Code,
        "`code`",
    );
    has(
        Language::Markdown,
        "[リンク](https://example.com)",
        TokenKind::Link,
        "リンク",
    );
    has(
        Language::Markdown,
        "[リンク](https://example.com)",
        TokenKind::Link,
        "https://example.com",
    );
    has(
        Language::Markdown,
        "- [x] 完了タスク",
        TokenKind::Attribute,
        "[x]",
    );
    has(Language::Markdown, "> 引用文", TokenKind::Punctuation, ">");
    // snake_case のアンダースコアは強調にしない
    let ks = kinds(Language::Markdown, "snake_case_name です");
    assert!(!ks.iter().any(|(k, _)| *k == TokenKind::Emphasis));
}

#[test]
fn python_basic() {
    let line = "def greet(name: str) -> str:";
    has(Language::Python, line, TokenKind::Keyword, "def");
    has(Language::Python, line, TokenKind::Function, "greet");
    has(Language::Python, line, TokenKind::Type, "str");

    has(
        Language::Python,
        "@dataclass",
        TokenKind::Attribute,
        "@dataclass",
    );
    has(
        Language::Python,
        "x = f\"hello {name}\"  # 挨拶",
        TokenKind::String,
        "f\"hello {name}\"",
    );
    has(
        Language::Python,
        "x = f\"hello {name}\"  # 挨拶",
        TokenKind::Comment,
        "# 挨拶",
    );
    has(
        Language::Python,
        "class Point(Base):",
        TokenKind::Type,
        "Point",
    );
    has(
        Language::Python,
        "    return self.x + 1_000",
        TokenKind::Variable,
        "self",
    );
    has(
        Language::Python,
        "    return self.x + 1_000",
        TokenKind::Number,
        "1_000",
    );
    has(
        Language::Python,
        "print(len(items))",
        TokenKind::Function,
        "print",
    );
}

#[test]
fn javascript_basic() {
    let line = "const msg = `hello ${name}`; // 挨拶";
    has(Language::JavaScript, line, TokenKind::Keyword, "const");
    has(
        Language::JavaScript,
        line,
        TokenKind::String,
        "`hello ${name}`",
    );
    has(Language::JavaScript, line, TokenKind::Comment, "// 挨拶");

    has(
        Language::JavaScript,
        "function add(a, b) { return a + b; }",
        TokenKind::Function,
        "add",
    );
    has(
        Language::JavaScript,
        "const obj = { name: \"Mi\", age: 20 };",
        TokenKind::Key,
        "name",
    );
    has(
        Language::JavaScript,
        "if (/^a+$/.test(s)) {}",
        TokenKind::String,
        "/^a+$/",
    );
    // 除算は正規表現にしない
    let ks = kinds(Language::JavaScript, "let q = a / b / c;");
    assert!(!ks.iter().any(|(k, _)| *k == TokenKind::String));
    has(
        Language::JavaScript,
        "class Foo extends Bar {}",
        TokenKind::Type,
        "Foo",
    );
}

#[test]
fn typescript_basic() {
    let line = "interface User { name: string; age?: number }";
    has(Language::TypeScript, line, TokenKind::Keyword, "interface");
    has(Language::TypeScript, line, TokenKind::Type, "User");
    has(Language::TypeScript, line, TokenKind::Type, "string");
    has(Language::TypeScript, line, TokenKind::Type, "number");
    has(
        Language::TypeScript,
        "@Component({ selector: 'app' })",
        TokenKind::Attribute,
        "@Component",
    );
    has(
        Language::TypeScript,
        "const x: Array<string> = [];",
        TokenKind::Type,
        "Array",
    );
}

#[test]
fn c_basic() {
    has(
        Language::C,
        "#include <stdio.h>",
        TokenKind::Preprocessor,
        "#include",
    );
    has(
        Language::C,
        "#include <stdio.h>",
        TokenKind::String,
        "<stdio.h>",
    );
    let line = "int main(void) { printf(\"hi\\n\"); return 0; }";
    has(Language::C, line, TokenKind::Type, "int");
    has(Language::C, line, TokenKind::Function, "main");
    has(Language::C, line, TokenKind::String, "\"hi\\n\"");
    has(Language::C, line, TokenKind::Keyword, "return");
    has(Language::C, "#define MAX 100", TokenKind::Macro, "MAX");
    has(
        Language::C,
        "char c = 'a'; /* comment */",
        TokenKind::String,
        "'a'",
    );
    has(
        Language::C,
        "char c = 'a'; /* comment */",
        TokenKind::Comment,
        "/* comment */",
    );
}

#[test]
fn cpp_basic() {
    let line = "std::vector<int> v = {1, 2, 3};";
    has(Language::Cpp, line, TokenKind::Type, "vector");
    has(Language::Cpp, line, TokenKind::Type, "int");
    has(Language::Cpp, line, TokenKind::Number, "1");
    has(
        Language::Cpp,
        "auto s = R\"(raw \" text)\";",
        TokenKind::String,
        "R\"(raw \" text)\"",
    );
    has(
        Language::Cpp,
        "[[nodiscard]] int f();",
        TokenKind::Attribute,
        "[[nodiscard]]",
    );
    has(
        Language::Cpp,
        "class Foo : public Bar {",
        TokenKind::Type,
        "Foo",
    );
    has(
        Language::Cpp,
        "nullptr_t p = nullptr;",
        TokenKind::Keyword,
        "nullptr",
    );
}

#[test]
fn html_basic() {
    let line = r#"<div class="container" id='main'>こんにちは</div>"#;
    has(Language::Html, line, TokenKind::Type, "div");
    has(Language::Html, line, TokenKind::Attribute, "class");
    has(Language::Html, line, TokenKind::String, "\"container\"");
    has(Language::Html, line, TokenKind::String, "'main'");
    has(Language::Html, line, TokenKind::Plain, "こんにちは");

    has(
        Language::Html,
        "<!-- コメント -->",
        TokenKind::Comment,
        "<!-- コメント -->",
    );
    has(
        Language::Html,
        "<!DOCTYPE html>",
        TokenKind::Keyword,
        "DOCTYPE",
    );
    has(
        Language::Html,
        "a &amp; b &#123;",
        TokenKind::Constant,
        "&amp;",
    );
    // script の中身は JavaScript として
    let ks = kinds(Language::Html, "<script>const x = 1;</script>");
    assert!(ks.contains(&(TokenKind::Keyword, "const")), "{ks:?}");
    // style の中身は CSS として
    let ks = kinds(Language::Html, "<style>.a { color: red; }</style>");
    assert!(ks.contains(&(TokenKind::Attribute, "color")), "{ks:?}");
}

#[test]
fn css_basic() {
    let line = ".container { color: #fff; margin: 0 auto; }";
    has(Language::Css, line, TokenKind::Attribute, ".container");
    has(Language::Css, line, TokenKind::Attribute, "color");
    has(Language::Css, line, TokenKind::Number, "#fff");
    has(Language::Css, line, TokenKind::Attribute, "margin");

    has(
        Language::Css,
        "@media (min-width: 600px) {",
        TokenKind::Keyword,
        "@media",
    );
    has(
        Language::Css,
        "@media (min-width: 600px) {",
        TokenKind::Number,
        "600px",
    );
    has(
        Language::Css,
        "a:hover { font-size: 1.5em; }",
        TokenKind::Type,
        "a",
    );
    has(
        Language::Css,
        "a:hover { font-size: 1.5em; }",
        TokenKind::Attribute,
        ":hover",
    );
    has(
        Language::Css,
        "a:hover { font-size: 1.5em; }",
        TokenKind::Number,
        "1.5em",
    );
    has(
        Language::Css,
        ":root { --main-color: rgb(0, 0, 0); }",
        TokenKind::Attribute,
        "--main-color",
    );
    has(
        Language::Css,
        ":root { --main-color: rgb(0, 0, 0); }",
        TokenKind::Function,
        "rgb",
    );
    has(
        Language::Css,
        "p { display: flex !important; }",
        TokenKind::Keyword,
        "flex",
    );
    has(
        Language::Css,
        "p { display: flex !important; }",
        TokenKind::Keyword,
        "!important",
    );
}

#[test]
fn yaml_basic() {
    has(Language::Yaml, "name: Mi", TokenKind::Key, "name");
    has(Language::Yaml, "name: Mi", TokenKind::Plain, " Mi");
    has(Language::Yaml, "  age: 20", TokenKind::Key, "age");
    has(Language::Yaml, "  age: 20", TokenKind::Number, "20");
    has(Language::Yaml, "enabled: true", TokenKind::Keyword, "true");
    has(
        Language::Yaml,
        "- item # コメント",
        TokenKind::Comment,
        "# コメント",
    );
    has(
        Language::Yaml,
        "url: https://example.com",
        TokenKind::Key,
        "url",
    );
    has(
        Language::Yaml,
        "\"quoted key\": 'value'",
        TokenKind::Key,
        "\"quoted key\"",
    );
    has(
        Language::Yaml,
        "\"quoted key\": 'value'",
        TokenKind::String,
        "'value'",
    );
    has(Language::Yaml, "anchor: &a 1", TokenKind::Attribute, "&a");
    has(Language::Yaml, "---", TokenKind::Keyword, "---");
}

#[test]
fn shell_basic() {
    let line = "echo \"hello $USER\" # 挨拶";
    has(Language::Shell, line, TokenKind::Function, "echo");
    has(Language::Shell, line, TokenKind::Variable, "$USER");
    has(Language::Shell, line, TokenKind::Comment, "# 挨拶");

    has(
        Language::Shell,
        "if [ -f file.txt ]; then",
        TokenKind::Keyword,
        "if",
    );
    has(
        Language::Shell,
        "export PATH=\"$HOME/bin:$PATH\"",
        TokenKind::Keyword,
        "export",
    );
    has(
        Language::Shell,
        "export PATH=\"$HOME/bin:$PATH\"",
        TokenKind::Key,
        "PATH",
    );
    has(
        Language::Shell,
        "for f in *.rs; do cargo check; done",
        TokenKind::Keyword,
        "for",
    );
    has(
        Language::Shell,
        "ls -la | grep -v target",
        TokenKind::Attribute,
        "-la",
    );
    has(
        Language::Shell,
        "result=$(git status)",
        TokenKind::Function,
        "git",
    );
    // a#b はコメントではない
    let ks = kinds(Language::Shell, "echo a#b");
    assert!(!ks.iter().any(|(k, _)| *k == TokenKind::Comment));
}

#[test]
fn powershell_basic() {
    let line = "Get-ChildItem -Path $env:HOME | Where-Object { $_.Length -gt 100 }";
    has(
        Language::PowerShell,
        line,
        TokenKind::Function,
        "Get-ChildItem",
    );
    has(Language::PowerShell, line, TokenKind::Attribute, "-Path");
    has(Language::PowerShell, line, TokenKind::Variable, "$env:HOME");
    has(Language::PowerShell, line, TokenKind::Keyword, "-gt");
    has(Language::PowerShell, line, TokenKind::Number, "100");

    has(
        Language::PowerShell,
        "$name = \"Mi\" # 名前",
        TokenKind::Variable,
        "$name",
    );
    has(
        Language::PowerShell,
        "$name = \"Mi\" # 名前",
        TokenKind::String,
        "\"Mi\"",
    );
    has(
        Language::PowerShell,
        "if ($x -eq $null) { return }",
        TokenKind::Keyword,
        "if",
    );
    has(
        Language::PowerShell,
        "if ($x -eq $null) { return }",
        TokenKind::Keyword,
        "$null",
    );
    has(
        Language::PowerShell,
        "[string]$s = 'it''s'",
        TokenKind::Type,
        "[string]",
    );
    has(
        Language::PowerShell,
        "[string]$s = 'it''s'",
        TokenKind::String,
        "'it''s'",
    );
}

#[test]
fn batch_basic() {
    has(Language::Batch, "@echo off", TokenKind::Keyword, "echo");
    has(Language::Batch, "set NAME=Mi", TokenKind::Keyword, "set");
    has(Language::Batch, "set NAME=Mi", TokenKind::Key, "NAME");
    has(
        Language::Batch,
        "echo Hello %NAME% !",
        TokenKind::Variable,
        "%NAME%",
    );
    has(
        Language::Batch,
        "REM これはコメント",
        TokenKind::Comment,
        "REM これはコメント",
    );
    has(
        Language::Batch,
        ":: コメント",
        TokenKind::Comment,
        ":: コメント",
    );
    has(Language::Batch, ":loop", TokenKind::Attribute, ":loop");
    has(
        Language::Batch,
        "if exist file.txt goto loop",
        TokenKind::Keyword,
        "if",
    );
    has(
        Language::Batch,
        "copy /Y a.txt b.txt",
        TokenKind::Attribute,
        "/Y",
    );
    has(
        Language::Batch,
        "for %%i in (*.txt) do echo %%i",
        TokenKind::Variable,
        "%%i",
    );
}

#[test]
fn lua_basic() {
    let line = "local function greet(name) -- 挨拶";
    has(Language::Lua, line, TokenKind::Keyword, "local");
    has(Language::Lua, line, TokenKind::Function, "greet");
    has(Language::Lua, line, TokenKind::Comment, "-- 挨拶");

    has(
        Language::Lua,
        "print(\"hello \" .. name)",
        TokenKind::Function,
        "print",
    );
    has(
        Language::Lua,
        "print(\"hello \" .. name)",
        TokenKind::String,
        "\"hello \"",
    );
    has(
        Language::Lua,
        "local t = { x = 1, y = 2 }",
        TokenKind::Key,
        "x",
    );
    has(
        Language::Lua,
        "if x ~= nil and x > 0 then",
        TokenKind::Keyword,
        "nil",
    );
    has(
        Language::Lua,
        "local s = [[long string]]",
        TokenKind::String,
        "[[long string]]",
    );
}

// ---------------------------------------------------------------------------
// 複数行の状態遷移
// ---------------------------------------------------------------------------

#[test]
fn multiline_block_comment() {
    let (lines, state) = kinds_lines(
        Language::Rust,
        &["let a = 1; /* comment", "still comment */ let b = 2;"],
    );
    assert!(lines[0].contains(&(TokenKind::Comment, "/* comment")));
    assert!(lines[1].contains(&(TokenKind::Comment, "still comment */")));
    assert!(lines[1].contains(&(TokenKind::Keyword, "let")));
    assert!(state.is_normal());
}

#[test]
fn rust_nested_block_comment() {
    let (lines, state) = kinds_lines(
        Language::Rust,
        &["/* outer /* inner */ still outer", "end */ let x = 1;"],
    );
    assert!(lines[1].contains(&(TokenKind::Comment, "end */")));
    assert!(lines[1].contains(&(TokenKind::Keyword, "let")));
    assert!(state.is_normal());
}

#[test]
fn multiline_string_python_triple() {
    let (lines, state) = kinds_lines(
        Language::Python,
        &["s = \"\"\"hello", "world\"\"\" + \"!\""],
    );
    assert!(lines[0].contains(&(TokenKind::String, "\"\"\"hello")));
    assert!(lines[1].contains(&(TokenKind::String, "world\"\"\"")));
    assert!(lines[1].contains(&(TokenKind::String, "\"!\"")));
    assert!(state.is_normal());
}

#[test]
fn multiline_template_string_js() {
    let (lines, state) = kinds_lines(
        Language::JavaScript,
        &["const s = `line1", "line2`; const t = 1;"],
    );
    assert!(lines[1].contains(&(TokenKind::String, "line2`")));
    assert!(lines[1].contains(&(TokenKind::Keyword, "const")));
    assert!(state.is_normal());
}

#[test]
fn multiline_raw_string_rust() {
    let (lines, state) = kinds_lines(Language::Rust, &["let s = r#\"hello", "world\"#;"]);
    assert!(lines[1].contains(&(TokenKind::String, "world\"#")));
    assert!(state.is_normal());
}

#[test]
fn multiline_lua_long_comment() {
    let (lines, state) = kinds_lines(
        Language::Lua,
        &[
            "--[==[ comment",
            "still ]=] comment",
            "end ]==] local x = 1",
        ],
    );
    assert!(lines[1].iter().all(|(k, _)| *k == TokenKind::Comment));
    assert!(lines[2].contains(&(TokenKind::Keyword, "local")));
    assert!(state.is_normal());
}

#[test]
fn multiline_html_comment_and_tag() {
    let (lines, state) = kinds_lines(Language::Html, &["<!-- comment", "still --> <p>hi</p>"]);
    assert!(lines[1].contains(&(TokenKind::Comment, "still -->")));
    assert!(lines[1].contains(&(TokenKind::Type, "p")));
    assert!(state.is_normal());

    // 属性が次行に続くタグ
    let (lines, state) = kinds_lines(Language::Html, &["<div", "  class=\"box\">text</div>"]);
    assert!(lines[1].contains(&(TokenKind::Attribute, "class")));
    assert!(lines[1].contains(&(TokenKind::Plain, "text")));
    assert!(state.is_normal());
}

#[test]
fn multiline_html_script() {
    let (lines, state) = kinds_lines(Language::Html, &["<script>", "const x = 1;", "</script>"]);
    assert!(lines[1].contains(&(TokenKind::Keyword, "const")));
    assert!(lines[2].contains(&(TokenKind::Type, "script")));
    assert!(state.is_normal());
}

#[test]
fn multiline_markdown_fence() {
    let (lines, state) = kinds_lines(
        Language::Markdown,
        &["```rust", "fn main() {}", "```", "after"],
    );
    assert!(lines[0].contains(&(TokenKind::Attribute, "rust")));
    assert!(lines[1].contains(&(TokenKind::Keyword, "fn")));
    assert!(lines[1].contains(&(TokenKind::Function, "main")));
    assert!(lines[2].contains(&(TokenKind::Code, "```")));
    assert!(state.is_normal());

    // 言語指定なしフェンスはコード色
    let (lines, state) = kinds_lines(Language::Markdown, &["```", "plain code", "```"]);
    assert!(lines[1].contains(&(TokenKind::Code, "plain code")));
    assert!(state.is_normal());
}

#[test]
fn multiline_shell_heredoc() {
    let (lines, state) = kinds_lines(
        Language::Shell,
        &["cat <<EOF", "hello $USER", "EOF", "echo done"],
    );
    assert!(lines[1].iter().all(|(k, _)| *k == TokenKind::String));
    assert!(lines[3].contains(&(TokenKind::Function, "echo")));
    assert!(state.is_normal());
}

#[test]
fn multiline_yaml_block_scalar() {
    let (lines, state) = kinds_lines(
        Language::Yaml,
        &["text: |", "  line one", "  line two", "next: 1"],
    );
    assert!(lines[1].contains(&(TokenKind::String, "  line one")));
    assert!(lines[2].contains(&(TokenKind::String, "  line two")));
    assert!(lines[3].contains(&(TokenKind::Key, "next")));
    assert!(state.is_normal());
}

#[test]
fn multiline_toml_triple_string() {
    let (lines, state) = kinds_lines(Language::Toml, &["s = \"\"\"hello", "world\"\"\""]);
    assert!(lines[1].contains(&(TokenKind::String, "world\"\"\"")));
    assert!(state.is_normal());
}

#[test]
fn multiline_powershell_block_comment_and_herestring() {
    let (lines, state) = kinds_lines(Language::PowerShell, &["<# comment", "still #> $x = 1"]);
    assert!(lines[1].contains(&(TokenKind::Comment, "still #>")));
    assert!(lines[1].contains(&(TokenKind::Variable, "$x")));
    assert!(state.is_normal());

    let (lines, state) = kinds_lines(
        Language::PowerShell,
        &["$s = @\"", "hello", "\"@", "$t = 2"],
    );
    assert!(lines[1].contains(&(TokenKind::String, "hello")));
    assert!(lines[3].contains(&(TokenKind::Variable, "$t")));
    assert!(state.is_normal());
}

#[test]
fn state_is_hashable_and_comparable() {
    use std::collections::HashSet;
    let (_, s1) = highlight_line(Language::Rust, "/* open", &State::normal());
    let (_, s2) = highlight_line(Language::Rust, "/* open", &State::normal());
    assert_eq!(s1, s2);
    assert_ne!(s1, State::normal());
    let mut set = HashSet::new();
    set.insert(s1.clone());
    assert!(set.contains(&s2));
}

// ---------------------------------------------------------------------------
// 日本語・マルチバイト
// ---------------------------------------------------------------------------

#[test]
fn japanese_lines() {
    // 日本語コメント・文字列・識別子でバイト範囲が正しいこと
    let line = "let 変数 = \"こんにちは世界\"; // 日本語コメント";
    let ks = kinds(Language::Rust, line);
    assert!(
        ks.contains(&(TokenKind::String, "\"こんにちは世界\"")),
        "{ks:?}"
    );
    assert!(
        ks.contains(&(TokenKind::Comment, "// 日本語コメント")),
        "{ks:?}"
    );
    // 空白と同種（Plain）の識別子は統合される
    assert!(
        ks.iter()
            .any(|(k, text)| *k == TokenKind::Plain && text.contains("変数")),
        "{ks:?}"
    );

    // タブ・全角スペース混じり
    let line = "\tlet　x = 1;";
    kinds(Language::Rust, line);

    // 絵文字を含む行
    let line = "print(\"🎉 パーティー 🎊\")";
    has(
        Language::Python,
        line,
        TokenKind::String,
        "\"🎉 パーティー 🎊\"",
    );

    // 全言語で日本語行が panic せずカバーされる
    for lang in Language::ALL {
        kinds(*lang, "日本語のテキスト　タブ\t混じり \"文字列\" 123");
        kinds(*lang, "");
        kinds(*lang, "   ");
        kinds(*lang, "\t");
    }
}

#[test]
fn coverage_on_assorted_lines() {
    let samples: &[(Language, &str)] = &[
        (
            Language::Rust,
            "impl<T: Clone> Foo<T> for Bar { fn f(&self) -> Option<T> { None } }",
        ),
        (Language::Rust, "let x = a?.b().c::<u32>()?;"),
        (
            Language::Python,
            "x = [i**2 for i in range(10) if i % 2 == 0]",
        ),
        (
            Language::JavaScript,
            "const {a, b: c = 1, ...rest} = obj?.nested ?? {};",
        ),
        (
            Language::TypeScript,
            "type ID = string | number; const f = <T,>(x: T): T => x;",
        ),
        (
            Language::C,
            "for (int i = 0; i < n; i++) { arr[i] = i * 2; }",
        ),
        (
            Language::Cpp,
            "template <typename T> T add(T a, T b) { return a + b; }",
        ),
        (Language::Html, "<input type=\"text\" disabled value=hello>"),
        (
            Language::Css,
            "@media screen and (max-width: 768px) { .a > .b::before { content: \"\"; } }",
        ),
        (Language::Yaml, "- name: test\n"),
        (Language::Yaml, "list: [1, 2, {a: b}]"),
        (
            Language::Shell,
            "if [[ $x == *.txt && -f $x ]]; then echo ok; fi",
        ),
        (
            Language::PowerShell,
            "foreach ($i in 1..10) { Write-Host $i }",
        ),
        (
            Language::Batch,
            "if \"%VAR%\"==\"1\" (echo yes) else (echo no)",
        ),
        (Language::Lua, "for i, v in ipairs(t) do print(i, v) end"),
        (Language::Markdown, "| 列1 | 列2 |"),
        (Language::Toml, "arr = [1, 2, 3] # 配列"),
        (Language::Json, "[1, 2.5, \"three\", false, null]"),
    ];
    for (lang, line) in samples {
        kinds(*lang, line);
    }
    // 改行付きの行
    kinds(Language::Rust, "let x = 1;\n");
    kinds(Language::Rust, "let x = 1;\r\n");
    kinds(Language::Shell, "echo hi\n");
}

#[test]
fn convenience_apis() {
    let lines = highlight_lines(Language::Rust, ["/* a", "b */", "let x = 1;"]);
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[2][0].kind, TokenKind::Keyword);

    let text = highlight_text(Language::Python, "x = 1\ny = 2\n");
    assert_eq!(text.len(), 2);

    let mut hl = Highlighter::new(Language::Rust);
    assert_eq!(hl.language(), Language::Rust);
    hl.highlight_line("/* open");
    assert!(!hl.state().is_normal());
    hl.highlight_line("close */");
    assert!(hl.state().is_normal());
    hl.reset();
    assert!(hl.state().is_normal());
}

#[test]
fn shell_deep_command_substitution_does_not_overflow() {
    // $(...) を 4000 重にネストしてもスタックオーバーフローしない（高23）
    let mut line = "echo ".to_string();
    for _ in 0..4000 {
        line.push_str("$(");
    }
    line.push_str("true");
    for _ in 0..4000 {
        line.push(')');
    }
    let (tokens, _) = highlight_line(Language::Shell, &line, &State::normal());
    assert_cover(&line, &tokens);

    // 通常のネストは今までどおり色分けされる
    has(
        Language::Shell,
        "echo $(echo $(date))",
        TokenKind::Function,
        "echo",
    );
}

#[test]
fn adversarial_lines_are_linear_enough() {
    // 閉じ記号のない開始記号が大量にある 16KB 行でも二乗時間にならない（高24）
    let cases: Vec<(Language, String)> = vec![
        (Language::Markdown, "[".repeat(16_384)),
        (Language::Markdown, "![".repeat(8_192)),
        (Language::Markdown, "<".repeat(16_384)),
        (Language::Markdown, "*a ".repeat(5_461)),
        (Language::Css, "!".repeat(16_384)),
        (Language::PowerShell, "[".repeat(16_384)),
        (Language::PowerShell, "${".repeat(8_192)),
        (Language::Shell, "${".repeat(8_192)),
        (Language::Batch, "!".repeat(16_384)),
        (Language::Cpp, "R\"x ".repeat(4_096)),
        (Language::JavaScript, "= /[a ".repeat(2_730)),
    ];
    for (lang, line) in cases {
        let start = std::time::Instant::now();
        let (tokens, _) = highlight_line(lang, &line, &State::normal());
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{lang:?} が遅すぎる"
        );
        assert_cover(&line, &tokens);
    }
    // 通常のリンク・強調は今までどおり
    has(
        Language::Markdown,
        "[text](https://example.com)",
        TokenKind::Link,
        "text",
    );
    has(
        Language::Markdown,
        "**bold**",
        TokenKind::Emphasis,
        "**bold**",
    );
    has(
        Language::Css,
        "color: red !important;",
        TokenKind::Keyword,
        "!important",
    );
}

#[test]
fn rust_raw_string_many_hashes() {
    // # が 256 個以上でも終端判定がずれない
    let hashes = "#".repeat(300);
    let line1 = format!("let s = r{hashes}\"raw");
    let line2 = "still string";
    let line3 = format!("end\"{hashes};");
    let (lines, state) = kinds_lines(Language::Rust, &[&line1, line2, &line3]);
    assert!(lines[1].contains(&(TokenKind::String, "still string")));
    assert!(state.is_normal());

    // Lua の長括弧レベルが大きくても同様
    let equals = "=".repeat(300);
    let line1 = format!("local s = [{equals}[text");
    let line2 = format!("end]{equals}]");
    let (_lines, state) = kinds_lines(Language::Lua, &[&line1, &line2]);
    assert!(state.is_normal());
}
