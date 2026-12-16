//! 汎用多言語対応クレート。
//!
//! - 対応言語（日本語／英語／中国語・簡体字／韓国語）の列挙と表示名
//! - システム言語の自動認識（Windows: `GetUserDefaultLocaleName`、
//!   非Windows: 環境変数 `LC_ALL` / `LC_MESSAGES` / `LANG`）
//! - ロケール文字列（`ja-JP`, `ja_JP.UTF-8`, `zh-TW`, `C` 等）の解析
//! - 翻訳テーブル方式の文字列引き（キー → 文字列、`{name}` 埋め込み、
//!   英語 → キー自体へのフォールバック）
//!
//! 翻訳テーブル自体はアプリ側が持ち、このクレートは「登録して引く」
//! 仕組みだけを提供する。特定アプリへの依存はない（std のみ。
//! Windows のロケール取得だけ `windows-sys` を使う）。

/// 対応言語。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Language {
    Japanese,
    #[default]
    English,
    /// 中国語（簡体字）。繁体字ロケール（zh-TW / zh-HK 等）もここに寄せる
    /// （英語よりは読めるため。字形の違いは許容する）。
    SimplifiedChinese,
    Korean,
}

impl Language {
    /// 全対応言語（設定画面の選択肢などの順序）。
    pub const ALL: [Language; 4] = [
        Language::Japanese,
        Language::English,
        Language::SimplifiedChinese,
        Language::Korean,
    ];

    /// フォールバック先の言語。
    pub const FALLBACK: Language = Language::English;

    /// 言語コード（設定ファイル等への保存用）。例: `"ja"`, `"zh-CN"`。
    pub fn code(self) -> &'static str {
        match self {
            Language::Japanese => "ja",
            Language::English => "en",
            Language::SimplifiedChinese => "zh-CN",
            Language::Korean => "ko",
        }
    }

    /// その言語自身での表示名（設定画面の言語選択用）。
    pub fn display_name(self) -> &'static str {
        match self {
            Language::Japanese => "日本語",
            Language::English => "English",
            Language::SimplifiedChinese => "简体中文",
            Language::Korean => "한국어",
        }
    }

    /// 言語コード（[`Language::code`] の値や `ja-JP` 形式）から復元する。
    /// 未知のコードは `None`。
    pub fn from_code(code: &str) -> Option<Language> {
        parse_locale(code)
    }
}

/// ロケール文字列を対応言語にマッピングする。
///
/// `ja-JP` / `ja_JP.UTF-8` / `en-US` / `zh-CN` / `zh-TW` / `ko-KR` のような
/// BCP 47 / POSIX 形式を受け付ける。大文字小文字は区別しない。
/// `C` / `POSIX` / 空文字列 / 未知の言語は `None`（呼び出し側で
/// 英語などにフォールバックする）。
///
/// 中国語は地域・字形を問わず簡体字に寄せる（zh-TW / zh-HK / zh-Hant も
/// [`Language::SimplifiedChinese`]）。
pub fn parse_locale(locale: &str) -> Option<Language> {
    let locale = locale.trim();
    if locale.is_empty() {
        return None;
    }
    // POSIX形式の修飾子（@euro 等）と文字コード（.UTF-8 等）を落とす
    let locale = locale.split(['@', '.']).next().unwrap_or(locale);
    // 言語サブタグ（区切り `-` / `_` の前）だけを見る
    let primary = locale
        .split(['-', '_'])
        .next()
        .unwrap_or(locale)
        .to_ascii_lowercase();
    match primary.as_str() {
        "ja" | "jpn" => Some(Language::Japanese),
        "en" | "eng" => Some(Language::English),
        "zh" | "zho" | "chi" => Some(Language::SimplifiedChinese),
        "ko" | "kor" => Some(Language::Korean),
        // "c" / "posix" を含め、それ以外は未知
        _ => None,
    }
}

/// 環境変数の値（優先順位順）から言語を決める。
///
/// POSIX の優先順位は `LC_ALL` > `LC_MESSAGES` > `LANG`。
/// 空文字列の変数は未設定として扱い、次の変数を見る。
/// `C` / `POSIX` のように明示的に設定されたが対応言語でない場合は、
/// それより優先順位の低い変数を見ずに `None` を返す（POSIX準拠）。
pub fn language_from_env_values<'a>(
    lc_all: Option<&'a str>,
    lc_messages: Option<&'a str>,
    lang: Option<&'a str>,
) -> Option<Language> {
    for value in [lc_all, lc_messages, lang].into_iter().flatten() {
        if value.trim().is_empty() {
            continue;
        }
        return parse_locale(value);
    }
    None
}

/// システム言語を自動認識する。認識できない場合は英語。
///
/// - Windows: `GetUserDefaultLocaleName`（失敗時は
///   `GetUserDefaultUILanguage` の LANGID から判定）
/// - 非Windows: 環境変数 `LC_ALL` / `LC_MESSAGES` / `LANG`
pub fn detect_system_language() -> Language {
    #[cfg(windows)]
    {
        windows_locale_name()
            .as_deref()
            .and_then(parse_locale)
            .or_else(windows_ui_language)
            .unwrap_or(Language::FALLBACK)
    }
    #[cfg(not(windows))]
    {
        language_from_env_values(
            std::env::var("LC_ALL").ok().as_deref(),
            std::env::var("LC_MESSAGES").ok().as_deref(),
            std::env::var("LANG").ok().as_deref(),
        )
        .unwrap_or(Language::FALLBACK)
    }
}

/// Windows のユーザーロケール名（例: `"ja-JP"`）。
#[cfg(windows)]
fn windows_locale_name() -> Option<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    // LOCALE_NAME_MAX_LENGTH は 85
    let mut buffer = [0u16; 85];
    // SAFETY: buffer は書き込み可能な有効な領域で、長さを正しく渡している。
    let written = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    if written <= 1 {
        return None;
    }
    // written はヌル終端を含む文字数
    let name = String::from_utf16_lossy(&buffer[..(written - 1) as usize]);
    (!name.is_empty()).then_some(name)
}

/// Windows の UI 言語（LANGID の主言語ID）から判定するフォールバック。
#[cfg(windows)]
fn windows_ui_language() -> Option<Language> {
    use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
    // SAFETY: 引数なしで LANGID を返すだけのAPI。
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    // 主言語IDは下位10ビット
    match lang_id & 0x3ff {
        0x11 => Some(Language::Japanese),          // LANG_JAPANESE
        0x09 => Some(Language::English),           // LANG_ENGLISH
        0x04 => Some(Language::SimplifiedChinese), // LANG_CHINESE（繁体字含む）
        0x12 => Some(Language::Korean),            // LANG_KOREAN
        _ => None,
    }
}

/// 翻訳テーブル1言語分（キー, 文字列）の列。
pub type Table<'a> = &'a [(&'a str, &'a str)];

/// 翻訳テーブルを登録してキーで引く翻訳器。
///
/// 引き方は「現在の言語 → 英語 → キー自体」の順にフォールバックする。
/// テーブルは借用するので、アプリ側は `const` テーブルをそのまま渡せる。
#[derive(Clone, Debug)]
pub struct Translator<'a> {
    language: Language,
    /// 言語ごとの翻訳テーブルと、キー引き用インデックス。
    /// `t()` が呼ばれるたびにテーブルを線形走査しないよう、
    /// 登録時にハッシュマップを構築する。
    tables: Vec<(
        Language,
        Table<'a>,
        std::collections::HashMap<&'a str, &'a str>,
    )>,
}

impl<'a> Translator<'a> {
    /// 現在の言語を指定して作る。テーブルは [`Translator::register`] で足す。
    pub fn new(language: Language) -> Self {
        Self {
            language,
            tables: Vec::new(),
        }
    }

    /// 言語とその翻訳テーブルを登録する（同じ言語を再登録すると置き換わる）。
    pub fn register(&mut self, language: Language, table: Table<'a>) {
        // 重複キーは従来どおり先に現れた方を優先する。
        let mut index = std::collections::HashMap::with_capacity(table.len());
        for &(key, value) in table {
            index.entry(key).or_insert(value);
        }
        if let Some(slot) = self
            .tables
            .iter_mut()
            .find(|(lang, _, _)| *lang == language)
        {
            slot.1 = table;
            slot.2 = index;
        } else {
            self.tables.push((language, table, index));
        }
    }

    /// 現在の言語。
    pub fn language(&self) -> Language {
        self.language
    }

    /// 現在の言語を切り替える（即時反映。再起動不要）。
    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    /// 特定言語のテーブルでキーを引く（フォールバックなし）。
    pub fn lookup_in(&self, language: Language, key: &str) -> Option<&'a str> {
        self.tables
            .iter()
            .find(|(lang, _, _)| *lang == language)
            .and_then(|(_, _, index)| index.get(key).copied())
    }

    /// 現在の言語でキーを引く。無ければ英語、それも無ければキー自体。
    pub fn t(&self, key: &'a str) -> &'a str {
        self.lookup_in(self.language, key)
            .or_else(|| self.lookup_in(Language::FALLBACK, key))
            .unwrap_or(key)
    }

    /// キーを引いて `{name}` 形式のパラメータを埋め込む。
    ///
    /// 例: テーブル `"menu.opened": "開きました: {path}"` に対して
    /// `tf("menu.opened", &[("path", "memo.txt")])`。
    /// 対応するパラメータが無い `{name}` はそのまま残す。
    pub fn tf(&self, key: &'a str, params: &[(&str, &str)]) -> String {
        format_params(self.t(key), params)
    }
}

/// `{name}` 形式のプレースホルダをパラメータで置換する。
/// 対応するパラメータが無いプレースホルダはそのまま残す。
pub fn format_params(template: &str, params: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let name = &after[..close];
                match params.iter().find(|(key, _)| *key == name) {
                    Some((_, value)) => out.push_str(value),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_locale_common_forms() {
        assert_eq!(parse_locale("ja-JP"), Some(Language::Japanese));
        assert_eq!(parse_locale("ja_JP.UTF-8"), Some(Language::Japanese));
        assert_eq!(parse_locale("ja"), Some(Language::Japanese));
        assert_eq!(parse_locale("en-US"), Some(Language::English));
        assert_eq!(parse_locale("en_GB.UTF-8"), Some(Language::English));
        assert_eq!(parse_locale("zh-CN"), Some(Language::SimplifiedChinese));
        assert_eq!(
            parse_locale("zh_CN.UTF-8"),
            Some(Language::SimplifiedChinese)
        );
        assert_eq!(parse_locale("ko-KR"), Some(Language::Korean));
        assert_eq!(parse_locale("ko_KR.UTF-8"), Some(Language::Korean));
    }

    #[test]
    fn parse_locale_traditional_chinese_maps_to_simplified() {
        assert_eq!(parse_locale("zh-TW"), Some(Language::SimplifiedChinese));
        assert_eq!(parse_locale("zh-HK"), Some(Language::SimplifiedChinese));
        assert_eq!(
            parse_locale("zh-Hant-TW"),
            Some(Language::SimplifiedChinese)
        );
    }

    #[test]
    fn parse_locale_unknown_and_posix() {
        assert_eq!(parse_locale("C"), None);
        assert_eq!(parse_locale("C.UTF-8"), None);
        assert_eq!(parse_locale("POSIX"), None);
        assert_eq!(parse_locale("fr-FR"), None);
        assert_eq!(parse_locale("de_DE.UTF-8"), None);
        assert_eq!(parse_locale(""), None);
        assert_eq!(parse_locale("  "), None);
    }

    #[test]
    fn parse_locale_case_and_modifiers() {
        assert_eq!(parse_locale("JA-jp"), Some(Language::Japanese));
        assert_eq!(parse_locale("en_US@euro"), Some(Language::English));
        assert_eq!(parse_locale(" ja-JP "), Some(Language::Japanese));
    }

    #[test]
    fn env_priority_is_posix_order() {
        // LC_ALL が最優先
        assert_eq!(
            language_from_env_values(
                Some("ko_KR.UTF-8"),
                Some("ja_JP.UTF-8"),
                Some("en_US.UTF-8")
            ),
            Some(Language::Korean)
        );
        // LC_ALL が空なら LC_MESSAGES
        assert_eq!(
            language_from_env_values(Some(""), Some("ja_JP.UTF-8"), Some("en_US.UTF-8")),
            Some(Language::Japanese)
        );
        // LANG のみ
        assert_eq!(
            language_from_env_values(None, None, Some("zh_CN.UTF-8")),
            Some(Language::SimplifiedChinese)
        );
        // 何もなければ None
        assert_eq!(language_from_env_values(None, None, None), None);
        // LC_ALL=C は明示指定として扱い、LANG を見ない
        assert_eq!(
            language_from_env_values(Some("C"), None, Some("ja_JP.UTF-8")),
            None
        );
    }

    #[test]
    fn language_code_and_display_name() {
        for language in Language::ALL {
            assert_eq!(Language::from_code(language.code()), Some(language));
            assert!(!language.display_name().is_empty());
        }
        assert_eq!(Language::Japanese.display_name(), "日本語");
        assert_eq!(Language::English.display_name(), "English");
        assert_eq!(Language::SimplifiedChinese.display_name(), "简体中文");
        assert_eq!(Language::Korean.display_name(), "한국어");
        assert_eq!(Language::from_code("fr"), None);
    }

    const JA: Table = &[("menu.file", "ファイル"), ("opened", "開きました: {path}")];
    const EN: Table = &[
        ("menu.file", "File"),
        ("opened", "Opened: {path}"),
        ("only.en", "English only"),
    ];

    fn translator(language: Language) -> Translator<'static> {
        let mut translator = Translator::new(language);
        translator.register(Language::Japanese, JA);
        translator.register(Language::English, EN);
        translator
    }

    #[test]
    fn lookup_current_language() {
        assert_eq!(translator(Language::Japanese).t("menu.file"), "ファイル");
        assert_eq!(translator(Language::English).t("menu.file"), "File");
    }

    #[test]
    fn fallback_to_english_then_key() {
        let ja = translator(Language::Japanese);
        // 日本語テーブルに無いキーは英語
        assert_eq!(ja.t("only.en"), "English only");
        // どこにも無いキーはキー自体
        assert_eq!(ja.t("no.such.key"), "no.such.key");
        // 未登録の言語も英語フォールバック
        assert_eq!(translator(Language::Korean).t("menu.file"), "File");
    }

    #[test]
    fn parameter_embedding() {
        let ja = translator(Language::Japanese);
        assert_eq!(
            ja.tf("opened", &[("path", "memo.txt")]),
            "開きました: memo.txt"
        );
        // パラメータが無ければプレースホルダが残る
        assert_eq!(ja.tf("opened", &[]), "開きました: {path}");
        assert_eq!(
            format_params("{a}と{b}と{a}", &[("a", "1"), ("b", "2")]),
            "1と2と1"
        );
        assert_eq!(
            format_params("プレースホルダなし", &[("a", "1")]),
            "プレースホルダなし"
        );
        assert_eq!(
            format_params("閉じていない {a", &[("a", "1")]),
            "閉じていない {a"
        );
    }

    #[test]
    fn set_language_switches_immediately() {
        let mut translator = translator(Language::Japanese);
        assert_eq!(translator.t("menu.file"), "ファイル");
        translator.set_language(Language::English);
        assert_eq!(translator.language(), Language::English);
        assert_eq!(translator.t("menu.file"), "File");
    }

    #[test]
    fn register_replaces_same_language() {
        let mut translator = translator(Language::Japanese);
        const JA2: Table = &[("menu.file", "ファイル2")];
        translator.register(Language::Japanese, JA2);
        assert_eq!(translator.t("menu.file"), "ファイル2");
    }
    #[test]
    fn duplicate_keys_keep_first_and_large_table_lookup() {
        const DUP: Table = &[("k", "first"), ("k", "second")];
        let mut translator = Translator::new(Language::Japanese);
        translator.register(Language::Japanese, DUP);
        assert_eq!(translator.t("k"), "first");

        // 大きなテーブルでも末尾のキーが引ける（インデックス化の確認）
        let entries: Vec<(String, String)> = (0..10_000)
            .map(|i| (format!("key{i}"), format!("value{i}")))
            .collect();
        let table: Vec<(&str, &str)> = entries
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let mut translator = Translator::new(Language::English);
        translator.register(Language::English, &table);
        assert_eq!(translator.t("key9999"), "value9999");
        assert_eq!(translator.t("key0"), "value0");
        assert_eq!(translator.t("missing"), "missing");
    }
}
