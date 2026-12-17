//! テキストファイルの文字コード / 改行コード判定と変換。
//!
//! 対応するのは UTF-8（BOM あり / なし）、UTF-16LE / BE（BOM あり /
//! なしの推定含む）、Shift_JIS、EUC-JP、ISO-2022-JP、改行は LF / CRLF。
//! デコード結果のテキストは常に `\n` に正規化される。
//!
//! 判定で失われた情報は [`Decoded`] の `bom` / `lossy` /
//! `likely_binary` / `mixed_newlines` で呼び出し側に伝える。
//! 特に `lossy`（置換文字が発生した）や `likely_binary` のファイルを
//! そのまま上書き保存すると元のバイト列は復元できないので、
//! 呼び出し側で警告・保存拒否などの判断をすること。
//! エンコード側も [`encode_detailed`] / [`encode_checked`] で
//! 表せない文字を検出できる（従来の [`encode`] は黙って置換する）。

/// 文字コード。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    Utf8,
    ShiftJis,
    Utf16Le,
    Utf16Be,
    EucJp,
    Iso2022Jp,
}

impl Encoding {
    pub fn name(&self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::ShiftJis => "Shift_JIS",
            Encoding::Utf16Le => "UTF-16LE",
            Encoding::Utf16Be => "UTF-16BE",
            Encoding::EucJp => "EUC-JP",
            Encoding::Iso2022Jp => "ISO-2022-JP",
        }
    }

    /// `"UTF-8"` / `"Shift_JIS"` 等（大文字小文字・区切り文字の揺れを許容）から復元する。
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" => Some(Encoding::Utf8),
            "shift_jis" | "shift-jis" | "shiftjis" | "sjis" => Some(Encoding::ShiftJis),
            "utf-16le" | "utf16le" | "utf-16" | "utf16" => Some(Encoding::Utf16Le),
            "utf-16be" | "utf16be" => Some(Encoding::Utf16Be),
            "euc-jp" | "eucjp" => Some(Encoding::EucJp),
            "iso-2022-jp" | "iso2022jp" => Some(Encoding::Iso2022Jp),
            _ => None,
        }
    }

    /// この文字コードで表せない文字があり得るか（UTF 系は常に表せる）。
    pub fn is_lossy_capable(&self) -> bool {
        matches!(
            self,
            Encoding::ShiftJis | Encoding::EucJp | Encoding::Iso2022Jp
        )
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
    /// 先頭に BOM があったか。保存時に BOM を保持するには
    /// [`encode_with_bom`] / [`encode_detailed`] にこの値を渡すこと
    /// （従来の [`encode`] は UTF-8 BOM を付けない。UTF-16 の場合は
    /// 常に BOM を付ける）。
    pub bom: bool,
    /// デコードで置換文字が発生したか（不正バイト・対応外の符号など）。
    /// 真の場合、このテキストを上書き保存すると元のバイト列は失われる。
    pub lossy: bool,
    /// バイナリファイルらしいか（NUL バイト、既知のバイナリ形式の
    /// マジック、制御文字や置換文字の比率が高い等）。
    /// 真の場合はテキストとして保存しない判断を推奨する。
    pub likely_binary: bool,
    /// CRLF / 単独 LF / 単独 CR が混在していたか。
    /// 保存すると [`Decoded::newline`] の形式に統一される。
    pub mixed_newlines: bool,
}

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
const UTF16LE_BOM: [u8; 2] = [0xFF, 0xFE];
const UTF16BE_BOM: [u8; 2] = [0xFE, 0xFF];
const UTF32LE_BOM: [u8; 4] = [0xFF, 0xFE, 0x00, 0x00];
const UTF32BE_BOM: [u8; 4] = [0x00, 0x00, 0xFE, 0xFF];

/// バイト列をデコードする。
///
/// 判定順:
/// - UTF-32 BOM は中身を正しく読み、UTF-8 として返す（保存で UTF-8 化）。
/// - UTF-16LE / BE BOM、UTF-8 BOM。
/// - ISO-2022-JP のエスケープシーケンス。
/// - BOM なし UTF-16（ASCII 文字の NUL パターンから推定）。
/// - UTF-8 として妥当なら UTF-8。
/// - そうでなければ Shift_JIS / EUC-JP のうち置換の少ない方
///   （同点なら Shift_JIS。EUC-JP の全角が Shift_JIS の半角カタカナ列に
///   見える場合は EUC-JP を選ぶ）。
///
/// 改行は CRLF が過半数なら `CrLf`、それ以外（改行なし含む）は `Lf` と
/// 判定し、テキストは `\n` に正規化する。混在は `mixed_newlines` に残る。
pub fn decode(bytes: &[u8]) -> Decoded {
    decode_inner(bytes)
}

/// 所有権を受け取るデコード（ファイル読み込み用）。
/// UTF-8 として妥当な通常ファイルでは読み込んだバイト列をそのまま
/// 文字列として再利用し、コピーを作らない。判定規則は [`decode`] と同じ。
pub fn decode_owned(bytes: Vec<u8>) -> Decoded {
    // 高速経路: BOM なし・NUL なし・ESC なしで UTF-8 として妥当な場合だけ
    // 所有文字列を再利用する。それ以外は通常判定に回す。
    let fast_path = !bytes.starts_with(&UTF8_BOM)
        && !bytes.starts_with(&UTF16LE_BOM)
        && !bytes.starts_with(&UTF16BE_BOM)
        && !bytes.iter().any(|&b| b == 0 || b == 0x1B);
    if fast_path {
        match String::from_utf8(bytes) {
            Ok(text) => {
                let binary = has_binary_magic(text.as_bytes()) || control_ratio_high(&text);
                return finish_decoded(text, Encoding::Utf8, false, false, binary);
            }
            Err(error) => return decode_inner(&error.into_bytes()),
        }
    }
    decode_inner(&bytes)
}

fn decode_inner(bytes: &[u8]) -> Decoded {
    // UTF-32 BOM（UTF-16LE BOM の拡張形なので先に見る）
    if let Some(rest) = bytes.strip_prefix(&UTF32LE_BOM) {
        let (text, lossy) = decode_utf32(rest, true);
        return finish_decoded(text, Encoding::Utf8, true, lossy, false);
    }
    if let Some(rest) = bytes.strip_prefix(&UTF32BE_BOM) {
        let (text, lossy) = decode_utf32(rest, false);
        return finish_decoded(text, Encoding::Utf8, true, lossy, false);
    }
    if let Some(rest) = bytes.strip_prefix(&UTF16LE_BOM) {
        let (text, lossy) = decode_utf16(rest, true);
        return finish_decoded(text, Encoding::Utf16Le, true, lossy, false);
    }
    if let Some(rest) = bytes.strip_prefix(&UTF16BE_BOM) {
        let (text, lossy) = decode_utf16(rest, false);
        return finish_decoded(text, Encoding::Utf16Be, true, lossy, false);
    }
    if let Some(rest) = bytes.strip_prefix(&UTF8_BOM) {
        let (text, lossy) = match std::str::from_utf8(rest) {
            Ok(s) => (s.to_owned(), false),
            Err(_) => (String::from_utf8_lossy(rest).into_owned(), true),
        };
        return finish_decoded(text, Encoding::Utf8, true, lossy, false);
    }
    if looks_like_iso2022_jp(bytes) {
        let (cow, _, had_errors) = encoding_rs::ISO_2022_JP.decode(bytes);
        return finish_decoded(
            cow.into_owned(),
            Encoding::Iso2022Jp,
            false,
            had_errors,
            false,
        );
    }
    if let Some(encoding) = detect_utf16_without_bom(bytes) {
        let (text, lossy) = decode_utf16(bytes, encoding == Encoding::Utf16Le);
        // 推定が外れて制御文字だらけならバイナリとして伝える。
        let binary = control_ratio_high(&text);
        return finish_decoded(text, encoding, false, lossy, binary);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        let binary = has_binary_magic(bytes) || s.contains('\0') || control_ratio_high(s);
        return finish_decoded(s.to_owned(), Encoding::Utf8, false, false, binary);
    }
    // Shift_JIS / EUC-JP のどちらか（置換の少なさで選ぶ）。
    let (sjis_text, _, sjis_errors) = encoding_rs::SHIFT_JIS.decode(bytes);
    let (euc_text, _, euc_errors) = encoding_rs::EUC_JP.decode(bytes);
    let sjis_replacements = count_replacements(&sjis_text);
    let euc_replacements = count_replacements(&euc_text);
    let choose_euc = if euc_replacements != sjis_replacements {
        euc_replacements < sjis_replacements
    } else if euc_replacements == 0 {
        // 両方無損失で読める場合、EUC-JP の全角列は Shift_JIS では
        // 半角カタカナ列に見える。半角カタカナが支配的なら EUC-JP とみなす。
        let halfwidth = sjis_text
            .chars()
            .filter(|c| ('\u{FF61}'..='\u{FF9F}').contains(c))
            .count();
        let non_ascii = sjis_text.chars().filter(|c| !c.is_ascii()).count();
        halfwidth >= 2 && halfwidth * 2 >= non_ascii
    } else {
        false // 同点で置換ありなら従来どおり Shift_JIS
    };
    let (text, encoding, lossy) = if choose_euc {
        (euc_text.into_owned(), Encoding::EucJp, euc_errors)
    } else {
        (sjis_text.into_owned(), Encoding::ShiftJis, sjis_errors)
    };
    let binary = has_binary_magic(bytes)
        || text.contains('\0')
        || control_ratio_high(&text)
        || replacement_ratio_high(&text);
    finish_decoded(text, encoding, false, lossy, binary)
}

fn finish_decoded(
    text: String,
    encoding: Encoding,
    bom: bool,
    lossy: bool,
    likely_binary: bool,
) -> Decoded {
    let (newline, mixed_newlines) = detect_newline(&text);
    Decoded {
        text: normalize_newlines_owned(text),
        encoding,
        newline,
        bom,
        lossy,
        likely_binary,
        mixed_newlines,
    }
}

/// UTF-16 バイト列をデコードする。不正なサロゲート・奇数バイトは
/// 置換文字にして `lossy` を立てる。
fn decode_utf16(bytes: &[u8], little_endian: bool) -> (String, bool) {
    let mut lossy = bytes.len() % 2 == 1;
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| {
        if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        }
    });
    let mut text = String::with_capacity(bytes.len() / 2);
    for decoded in char::decode_utf16(units) {
        match decoded {
            Ok(c) => text.push(c),
            Err(_) => {
                lossy = true;
                text.push('\u{FFFD}');
            }
        }
    }
    (text, lossy)
}

/// UTF-32 バイト列をデコードする（保存時は UTF-8 化される前提）。
fn decode_utf32(bytes: &[u8], little_endian: bool) -> (String, bool) {
    let mut lossy = !bytes.len().is_multiple_of(4);
    let mut text = String::with_capacity(bytes.len() / 4);
    for chunk in bytes.as_chunks::<4>().0 {
        let value = if little_endian {
            u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        } else {
            u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        };
        match char::from_u32(value) {
            Some(c) => text.push(c),
            None => {
                lossy = true;
                text.push('\u{FFFD}');
            }
        }
    }
    (text, lossy)
}

/// ISO-2022-JP らしいエスケープシーケンス（ESC $ B / ESC $ ( B /
/// ESC ( B / ESC ( J 等）を含み、NUL を含まないか。
fn looks_like_iso2022_jp(bytes: &[u8]) -> bool {
    if bytes.contains(&0) {
        return false;
    }
    bytes.windows(3).any(|w| {
        w[0] == 0x1B
            && ((w[1] == b'$' && matches!(w[2], b'B' | b'@' | b'('))
                || (w[1] == b'(' && matches!(w[2], b'B' | b'J' | b'I')))
    })
}

/// BOM なし UTF-16 の推定。ASCII 文字（改行含む）の NUL パターンが
/// 片側にだけ現れる場合に限る（日本語だけ・改行なし等は推定しない）。
fn detect_utf16_without_bom(bytes: &[u8]) -> Option<Encoding> {
    if bytes.len() < 4 || bytes.len() % 2 == 1 {
        return None;
    }
    let is_ascii_text = |b: u8| matches!(b, b'\t' | b'\n' | b'\r' | 0x20..=0x7E);
    let mut le_ascii = 0usize;
    let mut be_ascii = 0usize;
    let mut nul_pairs = 0usize;
    // 先頭 512 ペア（1KB）だけ見る。
    for pair in bytes.as_chunks::<2>().0.iter().take(512) {
        match (pair[0], pair[1]) {
            (b, 0) if is_ascii_text(b) => {
                le_ascii += 1;
                nul_pairs += 1;
            }
            (0, b) if is_ascii_text(b) => {
                be_ascii += 1;
                nul_pairs += 1;
            }
            (0, _) | (_, 0) => nul_pairs += 1,
            _ => {}
        }
    }
    // ASCII パターンが 2 つ以上あり、逆側が無く、NUL を含むペアの
    // 大半を占める場合だけ UTF-16 とみなす。
    if le_ascii >= 2 && be_ascii == 0 && le_ascii * 2 >= nul_pairs {
        Some(Encoding::Utf16Le)
    } else if be_ascii >= 2 && le_ascii == 0 && be_ascii * 2 >= nul_pairs {
        Some(Encoding::Utf16Be)
    } else {
        None
    }
}

/// 既知のバイナリ形式のマジックバイトか。
fn has_binary_magic(bytes: &[u8]) -> bool {
    const MAGICS: &[&[u8]] = &[
        b"\x89PNG\r\n\x1A\n", // PNG
        b"\xFF\xD8\xFF",      // JPEG
        b"GIF8",              // GIF
        b"PK\x03\x04",        // ZIP
        b"PK\x05\x06",        // 空 ZIP
        b"\x1F\x8B",          // gzip
        b"%PDF-",             // PDF（テキスト抽出なしに保存すると壊れる）
        b"\x7FELF",           // ELF
        b"MZ",                // PE / EXE（後段の判定と併用せず単独では弱いが安全側）
        b"RIFF",              // WAV / WebP 等
        b"\x00asm",           // WebAssembly
        b"SQLite format 3\0",
    ];
    // "MZ" で始まるテキスト（例: "MZ..." という文章）を誤判定しないよう、
    // MZ は NUL を含む場合だけバイナリとみなす。
    if bytes.starts_with(b"MZ") && !bytes.contains(&0) {
        return MAGICS[..8].iter().any(|magic| bytes.starts_with(magic));
    }
    MAGICS.iter().any(|magic| bytes.starts_with(magic))
}

fn count_replacements(text: &str) -> usize {
    text.chars().filter(|&c| c == '\u{FFFD}').count()
}

/// 置換文字の比率が高い（符号判定が外れている／バイナリらしい）か。
fn replacement_ratio_high(text: &str) -> bool {
    let total = text.chars().count();
    total > 0 && count_replacements(text) * 20 > total // 5% 超
}

/// 制御文字（タブ・改行・復帰・フォームフィード以外）の比率が高いか。
fn control_ratio_high(text: &str) -> bool {
    let mut total = 0usize;
    let mut control = 0usize;
    for c in text.chars() {
        total += 1;
        if c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\u{000C}') {
            control += 1;
        }
    }
    total > 0 && control * 50 > total // 2% 超
}

/// エンコード結果（詳細版）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    /// 表せない文字が数値文字参照などに置換されたか。
    pub lossy: bool,
    /// 置換された文字の出現回数。
    pub unmappable_count: usize,
    /// 置換された文字の種類（最大 32 種。呼び出し側の警告表示用）。
    pub unmappable_chars: Vec<char>,
}

/// [`encode_checked`] のエラー。表せない文字がある場合に返す。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodeError {
    pub encoding: Encoding,
    pub unmappable_count: usize,
    pub unmappable_chars: Vec<char>,
}

impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} で表せない文字が {} 個あります: {:?}",
            self.encoding.name(),
            self.unmappable_count,
            self.unmappable_chars
        )
    }
}

impl std::error::Error for EncodeError {}

/// テキストを指定の文字コード / 改行コードでエンコードする。
///
/// 入力の改行はまず `\n` に正規化してから変換するので、`\r\n` を含む
/// テキストを渡しても二重変換にはならない。
/// Shift_JIS 等で表せない文字は数値文字参照に黙って置換される
/// （検出したい場合は [`encode_detailed`] / [`encode_checked`]）。
/// UTF-8 BOM は付けない。UTF-16LE / BE の場合は BOM を付ける
/// （BOM なしで書きたい場合は [`encode_with_bom`]）。
pub fn encode(text: &str, encoding: Encoding, newline: Newline) -> Vec<u8> {
    let bom = matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be);
    encode_detailed(text, encoding, newline, bom).bytes
}

/// BOM の有無を指定してエンコードする。
/// `bom` が真なら UTF-8 / UTF-16LE / UTF-16BE の先頭に BOM を付ける
/// （他の文字コードでは無視される）。表せない文字は黙って置換される。
pub fn encode_with_bom(text: &str, encoding: Encoding, newline: Newline, bom: bool) -> Vec<u8> {
    encode_detailed(text, encoding, newline, bom).bytes
}

/// エンコードし、表せない文字の有無・種類も返す。
pub fn encode_detailed(text: &str, encoding: Encoding, newline: Newline, bom: bool) -> Encoded {
    let normalized = normalize_newlines(text);
    let converted = match newline {
        Newline::Lf => normalized,
        Newline::CrLf => normalized.replace('\n', Newline::CrLf.as_str()),
    };
    if encoding == Encoding::Utf8 {
        // 損失はあり得ない。所有文字列をそのままバイト列に再利用する。
        return Encoded {
            bytes: add_bom(converted.into_bytes(), encoding, bom),
            lossy: false,
            unmappable_count: 0,
            unmappable_chars: Vec::new(),
        };
    }
    let (bytes, lossy) = match encoding {
        Encoding::Utf8 => unreachable!("上で処理済み"),
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let little_endian = encoding == Encoding::Utf16Le;
            let mut bytes = Vec::with_capacity(converted.len() * 2);
            for unit in converted.encode_utf16() {
                let pair = if little_endian {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                };
                bytes.extend_from_slice(&pair);
            }
            (bytes, false)
        }
        Encoding::ShiftJis => encode_with_encoding_rs(&converted, encoding_rs::SHIFT_JIS),
        Encoding::EucJp => encode_with_encoding_rs(&converted, encoding_rs::EUC_JP),
        Encoding::Iso2022Jp => encode_with_encoding_rs(&converted, encoding_rs::ISO_2022_JP),
    };
    let (unmappable_count, unmappable_chars) = if lossy {
        collect_unmappable(&converted, encoding)
    } else {
        (0, Vec::new())
    };
    Encoded {
        bytes: add_bom(bytes, encoding, bom),
        lossy,
        unmappable_count,
        unmappable_chars,
    }
}

/// `bom` が真で BOM を持つ文字コードなら先頭に BOM を付ける。
fn add_bom(mut bytes: Vec<u8>, encoding: Encoding, bom: bool) -> Vec<u8> {
    if !bom {
        return bytes;
    }
    let prefix: &[u8] = match encoding {
        Encoding::Utf8 => &UTF8_BOM,
        Encoding::Utf16Le => &UTF16LE_BOM,
        Encoding::Utf16Be => &UTF16BE_BOM,
        _ => return bytes,
    };
    let mut with_bom = Vec::with_capacity(prefix.len() + bytes.len());
    with_bom.extend_from_slice(prefix);
    with_bom.append(&mut bytes);
    with_bom
}

/// 表せない文字があればエラーにするエンコード（保存前の確認用）。
pub fn encode_checked(
    text: &str,
    encoding: Encoding,
    newline: Newline,
    bom: bool,
) -> Result<Vec<u8>, EncodeError> {
    let encoded = encode_detailed(text, encoding, newline, bom);
    if encoded.lossy {
        Err(EncodeError {
            encoding,
            unmappable_count: encoded.unmappable_count,
            unmappable_chars: encoded.unmappable_chars,
        })
    } else {
        Ok(encoded.bytes)
    }
}

fn encode_with_encoding_rs(
    text: &str,
    encoding: &'static encoding_rs::Encoding,
) -> (Vec<u8>, bool) {
    let (cow, _, had_errors) = encoding.encode(text);
    (cow.into_owned(), had_errors)
}

/// 表せない文字の出現回数と種類（最大 32 種）を数える。
/// 損失があった場合にだけ呼ぶ（1 文字ずつ試すため）。
fn collect_unmappable(text: &str, encoding: Encoding) -> (usize, Vec<char>) {
    let rs_encoding = match encoding {
        Encoding::ShiftJis => encoding_rs::SHIFT_JIS,
        Encoding::EucJp => encoding_rs::EUC_JP,
        Encoding::Iso2022Jp => encoding_rs::ISO_2022_JP,
        _ => return (0, Vec::new()),
    };
    let mut count = 0usize;
    let mut chars: Vec<char> = Vec::new();
    let mut buf = [0u8; 4];
    for c in text.chars() {
        let (_, _, had_errors) = rs_encoding.encode(c.encode_utf8(&mut buf));
        if had_errors {
            count += 1;
            if chars.len() < 32 && !chars.contains(&c) {
                chars.push(c);
            }
        }
    }
    (count, chars)
}

/// CRLF が改行全体の過半数なら `CrLf`、それ以外は `Lf`。
/// あわせて改行形式の混在（CRLF / 単独 LF / 単独 CR のうち 2 種以上）も返す。
fn detect_newline(text: &str) -> (Newline, bool) {
    // 大きなファイルでも速いよう、バイト単位の数え上げで判定する。
    let bytes = text.as_bytes();
    let crlf = text.matches("\r\n").count();
    let lf_total = bytes.iter().filter(|&&byte| byte == b'\n').count();
    let cr_total = bytes.iter().filter(|&&byte| byte == b'\r').count();
    let lone_lf = lf_total - crlf;
    let lone_cr = cr_total - crlf;
    let kinds = [crlf > 0, lone_lf > 0, lone_cr > 0]
        .iter()
        .filter(|&&present| present)
        .count();
    let newline = if crlf * 2 > crlf + lone_lf + lone_cr {
        Newline::CrLf
    } else {
        Newline::Lf
    };
    (newline, kinds >= 2)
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
        assert_eq!(Encoding::Utf16Le.name(), "UTF-16LE");
        assert_eq!(Encoding::Utf16Be.name(), "UTF-16BE");
        assert_eq!(Encoding::EucJp.name(), "EUC-JP");
        assert_eq!(Encoding::Iso2022Jp.name(), "ISO-2022-JP");
        for encoding in [
            Encoding::Utf8,
            Encoding::ShiftJis,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::EucJp,
            Encoding::Iso2022Jp,
        ] {
            assert_eq!(Encoding::from_name(encoding.name()), Some(encoding));
        }
        assert_eq!(Encoding::from_name("utf8"), Some(Encoding::Utf8));
        assert_eq!(Encoding::from_name("sjis"), Some(Encoding::ShiftJis));
        assert_eq!(Encoding::from_name("UTF-16"), Some(Encoding::Utf16Le));
        assert_eq!(Encoding::from_name("unknown"), None);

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
        assert!(!d.bom && !d.lossy && !d.likely_binary && !d.mixed_newlines);
    }

    #[test]
    fn decode_utf8_bom_is_stripped_and_reported() {
        let mut bytes = UTF8_BOM.to_vec();
        bytes.extend_from_slice("abc\r\ndef".as_bytes());
        let d = decode(&bytes);
        assert_eq!(d.text, "abc\ndef");
        assert_eq!(d.encoding, Encoding::Utf8);
        assert_eq!(d.newline, Newline::CrLf);
        assert!(d.bom);
        // BOM を保持して保存できる
        assert_eq!(
            encode_with_bom(&d.text, d.encoding, d.newline, d.bom),
            bytes
        );
        // 従来 encode は BOM を付けない（互換）
        assert_eq!(encode("abc", Encoding::Utf8, Newline::Lf), b"abc");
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
        assert!(!d.lossy);
    }

    #[test]
    fn decode_euc_jp_is_not_shift_jis() {
        // 「こんにちは」の EUC-JP バイト列
        let bytes: &[u8] = &[
            0xA4, 0xB3, 0xA4, 0xF3, 0xA4, 0xCB, 0xA4, 0xC1, 0xA4, 0xCF, 0x0A,
        ];
        let d = decode(bytes);
        assert_eq!(d.text, "こんにちは\n");
        assert_eq!(d.encoding, Encoding::EucJp);
        assert!(!d.lossy);
        // そのまま保存すれば元のバイト列に戻る
        assert_eq!(encode(&d.text, d.encoding, d.newline), bytes);
    }

    #[test]
    fn decode_iso2022_jp() {
        // ESC $ B こんにちは ESC ( B
        let mut bytes = vec![0x1B, b'$', b'B'];
        bytes.extend_from_slice(&[0x24, 0x33, 0x24, 0x73, 0x24, 0x4B, 0x24, 0x41, 0x24, 0x4F]);
        bytes.extend_from_slice(&[0x1B, b'(', b'B', b'\n']);
        let d = decode(&bytes);
        assert_eq!(d.text, "こんにちは\n");
        assert_eq!(d.encoding, Encoding::Iso2022Jp);
        assert!(!d.lossy);
    }

    #[test]
    fn decode_utf16_with_bom_roundtrips() {
        for encoding in [Encoding::Utf16Le, Encoding::Utf16Be] {
            let bytes = encode("こんにちは\r\n世界", encoding, Newline::CrLf);
            // encode は UTF-16 では BOM を付ける
            assert!(bytes.starts_with(if encoding == Encoding::Utf16Le {
                &UTF16LE_BOM
            } else {
                &UTF16BE_BOM
            }));
            let d = decode(&bytes);
            assert_eq!(d.text, "こんにちは\n世界");
            assert_eq!(d.encoding, encoding);
            assert_eq!(d.newline, Newline::CrLf);
            assert!(d.bom && !d.lossy && !d.likely_binary);
            assert_eq!(encode(&d.text, d.encoding, d.newline), bytes);
        }
    }

    #[test]
    fn decode_utf16_without_bom_is_detected() {
        let bytes = encode_with_bom("hello\nworld\n", Encoding::Utf16Le, Newline::Lf, false);
        let d = decode(&bytes);
        assert_eq!(d.text, "hello\nworld\n");
        assert_eq!(d.encoding, Encoding::Utf16Le);
        assert!(!d.bom && !d.lossy);

        let bytes = encode_with_bom("hello\nworld\n", Encoding::Utf16Be, Newline::Lf, false);
        let d = decode(&bytes);
        assert_eq!(d.text, "hello\nworld\n");
        assert_eq!(d.encoding, Encoding::Utf16Be);
    }

    #[test]
    fn decode_utf32_bom_reads_text_as_utf8() {
        let mut bytes = UTF32LE_BOM.to_vec();
        for c in "abc\n".chars() {
            bytes.extend_from_slice(&(c as u32).to_le_bytes());
        }
        let d = decode(&bytes);
        assert_eq!(d.text, "abc\n");
        assert_eq!(d.encoding, Encoding::Utf8);
        assert!(d.bom && !d.lossy && !d.likely_binary);
    }

    #[test]
    fn decode_lossy_and_binary_are_reported() {
        // 不正な UTF-8 BOM 付き
        let mut bytes = UTF8_BOM.to_vec();
        bytes.extend_from_slice(&[b'a', 0xFF, b'b']);
        let d = decode(&bytes);
        assert!(d.lossy);
        assert_eq!(d.text, "a\u{FFFD}b");

        // PNG マジック + バイナリ本体
        let mut png = b"\x89PNG\r\n\x1A\n".to_vec();
        png.extend_from_slice(&[0x00, 0x01, 0x02, 0xFF, 0xFE, 0x00, 0x10]);
        let d = decode(&png);
        assert!(d.likely_binary);

        // NUL を含む UTF-8 妥当なバイト列もバイナリ扱い
        let d = decode(b"abc\0def\0ghi");
        assert!(d.likely_binary);

        // 奇数バイトの UTF-16 は lossy
        let mut bytes = UTF16LE_BOM.to_vec();
        bytes.extend_from_slice(&[b'a', 0, b'b']);
        let d = decode(&bytes);
        assert_eq!(d.encoding, Encoding::Utf16Le);
        assert!(d.lossy);

        // 不正サロゲートは lossy
        let mut bytes = UTF16LE_BOM.to_vec();
        bytes.extend_from_slice(&[0x00, 0xD8, b'a', 0x00]); // 単独の上位サロゲート
        let d = decode(&bytes);
        assert!(d.lossy);
        assert!(d.text.contains('\u{FFFD}'));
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
        assert!(!d.lossy && !d.likely_binary);
    }

    #[test]
    fn newline_detection_majority_and_mixed() {
        assert_eq!(decode(b"a\r\nb\r\nc\n").newline, Newline::CrLf);
        assert!(decode(b"a\r\nb\r\nc\n").mixed_newlines);
        assert_eq!(decode(b"a\r\nb\nc\n").newline, Newline::Lf);
        // 同数なら過半数ではないので LF
        assert_eq!(decode(b"a\r\nb\n").newline, Newline::Lf);
        assert_eq!(decode(b"a\rb\r").newline, Newline::Lf);
        assert!(!decode(b"a\rb\r").mixed_newlines);
        assert!(decode(b"a\rb\nc").mixed_newlines);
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
            vec![0xA4, 0xB3, 0xA4, 0xF3, 0x0A],       // EUC-JP
            encode("hello\nworld\n", Encoding::Utf16Le, Newline::Lf),
            encode_with_bom("hello\nworld\n", Encoding::Utf16Be, Newline::Lf, false),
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
    fn encode_shift_jis_unmappable_is_replaced_and_detectable() {
        // 絵文字は Shift_JIS で表せない。encoding_rs は数値文字参照に置換する。
        let bytes = encode("😀", Encoding::ShiftJis, Newline::Lf);
        assert_eq!(bytes, b"&#128512;");

        let detailed = encode_detailed("a😀b😀🎉", Encoding::ShiftJis, Newline::Lf, false);
        assert!(detailed.lossy);
        assert_eq!(detailed.unmappable_count, 3);
        assert_eq!(detailed.unmappable_chars, vec!['😀', '🎉']);

        let error = encode_checked("😀", Encoding::ShiftJis, Newline::Lf, false).unwrap_err();
        assert_eq!(error.encoding, Encoding::ShiftJis);
        assert_eq!(error.unmappable_chars, vec!['😀']);

        // 表せるテキストはエラーにならない
        assert!(encode_checked("こんにちは", Encoding::ShiftJis, Newline::Lf, false).is_ok());
        assert!(encode_checked("😀", Encoding::Utf8, Newline::Lf, false).is_ok());
        assert!(encode_checked("😀", Encoding::Utf16Le, Newline::Lf, true).is_ok());
        let detailed = encode_detailed("こんにちは", Encoding::EucJp, Newline::Lf, false);
        assert!(!detailed.lossy && detailed.unmappable_count == 0);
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
