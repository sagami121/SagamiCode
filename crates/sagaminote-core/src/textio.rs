//! テキストファイルの文字コード / 改行コード判定と変換。
//!
//! 対応するのは UTF-8（BOM あり / なし）と Shift_JIS、改行は LF / CRLF。
//! デコード結果のテキストは常に `\n` に正規化される。

/// 文字コード。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Utf8,
    ShiftJis,
}

impl Encoding {
    pub fn name(&self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::ShiftJis => "Shift_JIS",
        }
    }

    /// `"UTF-8"` / `"Shift_JIS"`（大文字小文字・区切り文字の揺れを許容）から復元する。
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" => Some(Encoding::Utf8),
            "shift_jis" | "shift-jis" | "shiftjis" | "sjis" => Some(Encoding::ShiftJis),
            _ => None,
        }
    }
}

/// 改行コード。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Newline {
    Lf,
    CrLf,
}

impl Newline {
    pub fn name(&self) -> &'static str {
        match self {
            Newline::Lf => "LF",
            Newline::CrLf => "CRLF",
        }
    }

    /// `"LF"` / `"CRLF"`（大文字小文字を問わない）から復元する。
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "lf" => Some(Newline::Lf),
            "crlf" => Some(Newline::CrLf),
            _ => None,
        }
    }

    fn as_str(&self) -> &'static str {
        match self {
            Newline::Lf => "\n",
            Newline::CrLf => "\r\n",
        }
    }
}

/// デコード結果。`text` の改行は `\n` に正規化済み。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    pub newline: Newline,
}

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// バイト列をデコードする。
///
/// - UTF-8 BOM があれば除去して UTF-8 として読む（不正バイトは置換文字になる）。
/// - BOM がなく UTF-8 として妥当なら UTF-8。
/// - そうでなければ Shift_JIS としてデコードする。
/// - 改行は CRLF が過半数なら `CrLf`、それ以外（改行なし含む）は `Lf` と判定し、
///   テキストは `\n` に正規化する。
pub fn decode(bytes: &[u8]) -> Decoded {
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(&UTF8_BOM) {
        (String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8)
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        (s.to_owned(), Encoding::Utf8)
    } else {
        let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(bytes);
        (cow.into_owned(), Encoding::ShiftJis)
    };
    let newline = detect_newline(&text);
    Decoded {
        text: normalize_newlines_owned(text),
        encoding,
        newline,
    }
}

/// 所有権を受け取るデコード（ファイル読み込み用）。
/// UTF-8 として妥当なら読み込んだバイト列をそのまま文字列として再利用し、
/// コピーを作らない。判定・正規化の規則は [`decode`] と同じ。
pub fn decode_owned(bytes: Vec<u8>) -> Decoded {
    let (text, encoding) = if bytes.starts_with(&UTF8_BOM) {
        let rest = &bytes[UTF8_BOM.len()..];
        (String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8)
    } else {
        match String::from_utf8(bytes) {
            Ok(text) => (text, Encoding::Utf8),
            Err(error) => {
                let bytes = error.into_bytes();
                let (cow, _, _) = encoding_rs::SHIFT_JIS.decode(&bytes);
                (cow.into_owned(), Encoding::ShiftJis)
            }
        }
    };
    let newline = detect_newline(&text);
    Decoded {
        text: normalize_newlines_owned(text),
        encoding,
        newline,
    }
}

/// テキストを指定の文字コード / 改行コードでエンコードする。
///
/// 入力の改行はまず `\n` に正規化してから変換するので、`\r\n` を含む
/// テキストを渡しても二重変換にはならない。
/// Shift_JIS で表せない文字は `encoding_rs` の置換（数値文字参照）になる。
pub fn encode(text: &str, encoding: Encoding, newline: Newline) -> Vec<u8> {
    let normalized = normalize_newlines(text);
    let converted = match newline {
        Newline::Lf => normalized,
        Newline::CrLf => normalized.replace('\n', Newline::CrLf.as_str()),
    };
    match encoding {
        Encoding::Utf8 => converted.into_bytes(),
        Encoding::ShiftJis => {
            let (cow, _, _) = encoding_rs::SHIFT_JIS.encode(&converted);
            cow.into_owned()
        }
    }
}

/// CRLF が改行全体の過半数なら `CrLf`、それ以外は `Lf`。
fn detect_newline(text: &str) -> Newline {
    // 大きなファイルでも速いよう、バイト単位の数え上げで判定する。
    let bytes = text.as_bytes();
    let crlf = text.matches("\r\n").count();
    let lf_total = bytes.iter().filter(|&&byte| byte == b'\n').count();
    let cr_total = bytes.iter().filter(|&&byte| byte == b'\r').count();
    // 単独 LF + 単独 CR
    let other = (lf_total - crlf) + (cr_total - crlf);
    if crlf * 2 > crlf + other {
        Newline::CrLf
    } else {
        Newline::Lf
    }
}

fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_owned();
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// 改行正規化が不要なら所有文字列をそのまま返す（コピーを作らない）。
fn normalize_newlines_owned(text: String) -> String {
    if !text.contains('\r') {
        return text;
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_roundtrip() {
        assert_eq!(Encoding::Utf8.name(), "UTF-8");
        assert_eq!(Encoding::ShiftJis.name(), "Shift_JIS");
        assert_eq!(Encoding::from_name("UTF-8"), Some(Encoding::Utf8));
        assert_eq!(Encoding::from_name("utf8"), Some(Encoding::Utf8));
        assert_eq!(Encoding::from_name("Shift_JIS"), Some(Encoding::ShiftJis));
        assert_eq!(Encoding::from_name("sjis"), Some(Encoding::ShiftJis));
        assert_eq!(Encoding::from_name("EUC-JP"), None);

        assert_eq!(Newline::Lf.name(), "LF");
        assert_eq!(Newline::CrLf.name(), "CRLF");
        assert_eq!(Newline::from_name("LF"), Some(Newline::Lf));
        assert_eq!(Newline::from_name("crlf"), Some(Newline::CrLf));
        assert_eq!(Newline::from_name("CR"), None);
    }

    #[test]
    fn decode_utf8_lf() {
        let d = decode("こんにちは\n世界\n".as_bytes());
        assert_eq!(d.text, "こんにちは\n世界\n");
        assert_eq!(d.encoding, Encoding::Utf8);
        assert_eq!(d.newline, Newline::Lf);
    }

    #[test]
    fn decode_utf8_bom_is_stripped() {
        let mut bytes = UTF8_BOM.to_vec();
        bytes.extend_from_slice("abc\r\ndef".as_bytes());
        let d = decode(&bytes);
        assert_eq!(d.text, "abc\ndef");
        assert_eq!(d.encoding, Encoding::Utf8);
        assert_eq!(d.newline, Newline::CrLf);
    }

    #[test]
    fn decode_shift_jis() {
        // 「こんにちは」の Shift_JIS バイト列
        let bytes: &[u8] = &[
            0x82, 0xB1, 0x82, 0xF1, 0x82, 0xC9, 0x82, 0xBF, 0x82, 0xCD, 0x0D, 0x0A,
        ];
        let d = decode(bytes);
        assert_eq!(d.text, "こんにちは\n");
        assert_eq!(d.encoding, Encoding::ShiftJis);
        assert_eq!(d.newline, Newline::CrLf);
    }

    #[test]
    fn decode_ascii_is_utf8() {
        let d = decode(b"hello");
        assert_eq!(d.encoding, Encoding::Utf8);
        assert_eq!(d.newline, Newline::Lf); // 改行なしは LF
        let d = decode(b"");
        assert_eq!(d.text, "");
        assert_eq!(d.encoding, Encoding::Utf8);
        assert_eq!(d.newline, Newline::Lf);
    }

    #[test]
    fn newline_detection_majority() {
        assert_eq!(decode(b"a\r\nb\r\nc\n").newline, Newline::CrLf);
        assert_eq!(decode(b"a\r\nb\nc\n").newline, Newline::Lf);
        // 同数なら過半数ではないので LF
        assert_eq!(decode(b"a\r\nb\n").newline, Newline::Lf);
        assert_eq!(decode(b"a\rb\r").newline, Newline::Lf);
        // 単独 CR も \n に正規化される
        assert_eq!(decode(b"a\rb").text, "a\nb");
    }

    #[test]
    fn decode_owned_matches_decode() {
        for bytes in [
            "こんにちは\n世界\n".as_bytes().to_vec(),
            b"a\r\nb\r\n".to_vec(),
            [UTF8_BOM.as_slice(), b"abc\r\ndef"].concat(),
            vec![0x82, 0xB1, 0x82, 0xF1, 0x0D, 0x0A], // Shift_JIS
            Vec::new(),
        ] {
            assert_eq!(decode_owned(bytes.clone()), decode(&bytes));
        }
    }

    #[test]
    fn encode_utf8_crlf() {
        assert_eq!(
            encode("a\nb\n", Encoding::Utf8, Newline::CrLf),
            b"a\r\nb\r\n"
        );
        assert_eq!(encode("a\nb", Encoding::Utf8, Newline::Lf), b"a\nb");
        // 既に CRLF の入力を二重変換しない
        assert_eq!(encode("a\r\nb", Encoding::Utf8, Newline::CrLf), b"a\r\nb");
        assert_eq!(encode("a\r\nb", Encoding::Utf8, Newline::Lf), b"a\nb");
    }

    #[test]
    fn encode_shift_jis_roundtrip() {
        let bytes = encode("こんにちは\n世界", Encoding::ShiftJis, Newline::CrLf);
        let d = decode(&bytes);
        assert_eq!(d.text, "こんにちは\n世界");
        assert_eq!(d.encoding, Encoding::ShiftJis);
        assert_eq!(d.newline, Newline::CrLf);
    }

    #[test]
    fn encode_shift_jis_unmappable_is_replaced() {
        // 絵文字は Shift_JIS で表せない。encoding_rs は数値文字参照に置換する。
        let bytes = encode("😀", Encoding::ShiftJis, Newline::Lf);
        assert_eq!(bytes, b"&#128512;");
    }

    #[test]
    fn utf8_roundtrip() {
        let original = "一行目\n二行目\n";
        for newline in [Newline::Lf, Newline::CrLf] {
            let bytes = encode(original, Encoding::Utf8, newline);
            let d = decode(&bytes);
            assert_eq!(d.text, original);
            assert_eq!(d.encoding, Encoding::Utf8);
            assert_eq!(d.newline, newline);
        }
    }
}
