//! The text codecs a response is decoded with: `str(content, encoding, errors="replace")`
//! of `Response.text`, the codec lookup of CPython 3.13 behind it (`codecs.lookup`, with
//! `_Py_normalize_encoding`, `encodings.search_function` and `encodings.aliases`), and
//! `guess_json_utf` and `apparent_encoding` of requests.
//!
//! The lookup is complete: every module and alias CPython 3.13.13 knows is in the tables
//! at the end (generated from the reference, checked by the golden case
//! `requests/client/codec_lookup`). Decoding is ported for the codecs EOS meets: UTF-8,
//! UTF-8 with a BOM, ISO-8859-1, ASCII and cp1252; text in any other codec is the typed
//! error `Unported`.

use crate::error::{Class, Error, Result};

/// A text codec of the registry: `encodings.<module>` with its `CodecInfo.name`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Codec {
    /// The module of `encodings`.
    pub module: &'static str,
    /// `CodecInfo.name`.
    pub name: &'static str,
}

/// What `str(content, encoding)` finds for `encoding`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// A text codec.
    Text(Codec),
    /// A codec that is no text encoding (`hex`, `base64`): `LookupError`.
    NotText(&'static str),
    /// No codec: `LookupError: unknown encoding`.
    Unknown,
}

/// `_Py_normalize_encoding` on the UTF-8 bytes of the name: ASCII letters, digits and
/// dots, runs of anything else as one `_` between them, in lower case.
fn normalize(encoding: &str) -> String {
    let mut out = String::new();
    let mut punct = false;
    for byte in encoding.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'.' {
            if punct && !out.is_empty() {
                out.push('_');
            }
            punct = false;
            out.push(char::from(byte.to_ascii_lowercase()));
        } else {
            punct = true;
        }
    }
    out
}

/// `codecs.lookup(encoding)` as `str(content, encoding)` uses it.
///
/// # Errors
///
/// `ValueError: embedded null character` for a name with a NUL character.
pub fn lookup(encoding: &str) -> Result<Lookup> {
    if encoding.contains('\0') {
        return Err(Error::new(Class::ValueError, "embedded null character"));
    }
    let norm = normalize(encoding);
    let find = |key: &str| ALIASES.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let aliased = find(&norm).or_else(|| find(&norm.replace('.', "_")));
    let mut modnames: Vec<&str> = Vec::new();
    if let Some(aliased) = aliased {
        modnames.push(aliased);
    }
    modnames.push(&norm);
    for modname in modnames {
        if modname.is_empty() || modname.contains('.') {
            continue;
        }
        if modname == "aliases" {
            // `encodings.aliases` imports but has no `getregentry`.
            return Ok(Lookup::Unknown);
        }
        if let Some(&(module, name, text)) = MODULES.iter().find(|(m, _, _)| *m == modname) {
            return Ok(if text {
                Lookup::Text(Codec { module, name })
            } else {
                Lookup::NotText(name)
            });
        }
    }
    Ok(Lookup::Unknown)
}

const CP1252_HIGH: [Option<char>; 32] = [
    Some('\u{20ac}'),
    None,
    Some('\u{201a}'),
    Some('\u{0192}'),
    Some('\u{201e}'),
    Some('\u{2026}'),
    Some('\u{2020}'),
    Some('\u{2021}'),
    Some('\u{02c6}'),
    Some('\u{2030}'),
    Some('\u{0160}'),
    Some('\u{2039}'),
    Some('\u{0152}'),
    None,
    Some('\u{017d}'),
    None,
    None,
    Some('\u{2018}'),
    Some('\u{2019}'),
    Some('\u{201c}'),
    Some('\u{201d}'),
    Some('\u{2022}'),
    Some('\u{2013}'),
    Some('\u{2014}'),
    Some('\u{02dc}'),
    Some('\u{2122}'),
    Some('\u{0161}'),
    Some('\u{203a}'),
    Some('\u{0153}'),
    None,
    Some('\u{017e}'),
    Some('\u{0178}'),
];

/// `str(content, "utf-8", errors="replace")`.
pub fn utf8_replace(content: &[u8]) -> String {
    String::from_utf8_lossy(content).into_owned()
}

/// `str(content, codec, errors="replace")` for a text codec.
///
/// # Errors
///
/// `Unported` for a codec other than UTF-8 (with or without BOM), ISO-8859-1, ASCII and
/// cp1252.
pub fn decode_replace(content: &[u8], codec: Codec) -> Result<String> {
    Ok(match codec.module {
        "utf_8" => utf8_replace(content),
        "utf_8_sig" => utf8_replace(content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(content)),
        "latin_1" | "iso8859_1" => content.iter().map(|&b| char::from(b)).collect(),
        "ascii" => content
            .iter()
            .map(|&b| if b < 0x80 { char::from(b) } else { '\u{fffd}' })
            .collect(),
        "cp1252" => content
            .iter()
            .map(|&b| match b {
                0x80..=0x9f => CP1252_HIGH[usize::from(b - 0x80)].unwrap_or('\u{fffd}'),
                _ => char::from(b),
            })
            .collect(),
        _ => {
            return Err(Error::unported(format!(
                "the text of a response in the codec {}",
                eos_time::pystr::repr(codec.name)
            )));
        }
    })
}

/// `Response.apparent_encoding` (charset_normalizer 3.5.1) where it is ported: `ascii`
/// for printable ASCII with tabs and line ends; `utf-8` for valid UTF-8 whose ASCII
/// bytes are such text (for a short body valid in several encodings the detector may name
/// another), `UTF-8-SIG` with a BOM.
///
/// # Errors
///
/// `Unported` for any other content.
pub fn apparent_encoding(content: &[u8]) -> Result<&'static str> {
    let text = |b: u8| matches!(b, b'\t' | b'\n' | b'\r' | 0x20..=0x7e);
    if content.iter().all(|&b| text(b)) {
        Ok("ascii")
    } else if content.iter().all(|&b| b >= 0x80 || text(b)) && std::str::from_utf8(content).is_ok()
    {
        Ok(if content.starts_with(b"\xef\xbb\xbf") {
            "UTF-8-SIG"
        } else {
            "utf-8"
        })
    } else {
        Err(Error::new(
            Class::Unported,
            "apparent_encoding (charset_normalizer) of content that is neither printable ASCII nor UTF-8 text",
        ))
    }
}

/// `content.decode(encoding)` (errors `strict`) for the encodings [`guess_json_utf`]
/// names: `None` for a `UnicodeDecodeError` (which `Response.json` catches).
#[must_use]
pub fn decode_strict(content: &[u8], encoding: &str) -> Option<String> {
    match encoding {
        "utf-8" => std::str::from_utf8(content).ok().map(str::to_owned),
        "utf-8-sig" => {
            std::str::from_utf8(content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(content))
                .ok()
                .map(str::to_owned)
        }
        "utf-16" => match content.get(..2) {
            Some(b"\xff\xfe") => utf16(&content[2..], false),
            Some(b"\xfe\xff") => utf16(&content[2..], true),
            _ => utf16(content, false),
        },
        "utf-16-le" => utf16(content, false),
        "utf-16-be" => utf16(content, true),
        "utf-32" => match content.get(..4) {
            Some(b"\xff\xfe\x00\x00") => utf32(&content[4..], false),
            Some(b"\x00\x00\xfe\xff") => utf32(&content[4..], true),
            _ => utf32(content, false),
        },
        "utf-32-le" => utf32(content, false),
        "utf-32-be" => utf32(content, true),
        _ => None,
    }
}

fn utf16(content: &[u8], big_endian: bool) -> Option<String> {
    if !content.len().is_multiple_of(2) {
        return None;
    }
    let units = content.as_chunks::<2>().0.iter().map(|pair| {
        let bytes = [pair[0], pair[1]];
        if big_endian {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        }
    });
    char::decode_utf16(units)
        .collect::<std::result::Result<String, _>>()
        .ok()
}

fn utf32(content: &[u8], big_endian: bool) -> Option<String> {
    if !content.len().is_multiple_of(4) {
        return None;
    }
    content
        .as_chunks::<4>()
        .0
        .iter()
        .map(|quad| {
            let bytes = [quad[0], quad[1], quad[2], quad[3]];
            char::from_u32(if big_endian {
                u32::from_be_bytes(bytes)
            } else {
                u32::from_le_bytes(bytes)
            })
        })
        .collect()
}

/// `requests.utils.guess_json_utf(data)`.
pub fn guess_json_utf(data: &[u8]) -> Option<&'static str> {
    let sample = &data[..data.len().min(4)];
    if sample == b"\xff\xfe\x00\x00" || sample == b"\x00\x00\xfe\xff" {
        return Some("utf-32");
    }
    if sample.starts_with(b"\xef\xbb\xbf") {
        return Some("utf-8-sig");
    }
    if sample.starts_with(b"\xff\xfe") || sample.starts_with(b"\xfe\xff") {
        return Some("utf-16");
    }
    let nulls = sample.iter().filter(|&&b| b == 0).count();
    if nulls == 0 {
        return Some("utf-8");
    }
    let every_other = |start: usize| {
        sample
            .iter()
            .skip(start)
            .step_by(2)
            .copied()
            .collect::<Vec<u8>>()
    };
    if nulls == 2 {
        if every_other(0) == [0, 0] {
            return Some("utf-16-be");
        }
        if every_other(1) == [0, 0] {
            return Some("utf-16-le");
        }
    }
    if nulls == 3 {
        if sample.starts_with(b"\x00\x00\x00") {
            return Some("utf-32-be");
        }
        if sample.get(1..) == Some(b"\x00\x00\x00".as_slice()) {
            return Some("utf-32-le");
        }
    }
    None
}

/// The codec modules of `encodings` with a `getregentry`: module, codec name, text
/// encoding (`CodecInfo._is_text_encoding`). Generated from CPython 3.13.13.
pub(crate) const MODULES: &[(&str, &str, bool)] = &[
    ("ascii", "ascii", true),
    ("base64_codec", "base64", false),
    ("big5", "big5", true),
    ("big5hkscs", "big5hkscs", true),
    ("bz2_codec", "bz2", false),
    ("charmap", "charmap", true),
    ("cp037", "cp037", true),
    ("cp1006", "cp1006", true),
    ("cp1026", "cp1026", true),
    ("cp1125", "cp1125", true),
    ("cp1140", "cp1140", true),
    ("cp1250", "cp1250", true),
    ("cp1251", "cp1251", true),
    ("cp1252", "cp1252", true),
    ("cp1253", "cp1253", true),
    ("cp1254", "cp1254", true),
    ("cp1255", "cp1255", true),
    ("cp1256", "cp1256", true),
    ("cp1257", "cp1257", true),
    ("cp1258", "cp1258", true),
    ("cp273", "cp273", true),
    ("cp424", "cp424", true),
    ("cp437", "cp437", true),
    ("cp500", "cp500", true),
    ("cp720", "cp720", true),
    ("cp737", "cp737", true),
    ("cp775", "cp775", true),
    ("cp850", "cp850", true),
    ("cp852", "cp852", true),
    ("cp855", "cp855", true),
    ("cp856", "cp856", true),
    ("cp857", "cp857", true),
    ("cp858", "cp858", true),
    ("cp860", "cp860", true),
    ("cp861", "cp861", true),
    ("cp862", "cp862", true),
    ("cp863", "cp863", true),
    ("cp864", "cp864", true),
    ("cp865", "cp865", true),
    ("cp866", "cp866", true),
    ("cp869", "cp869", true),
    ("cp874", "cp874", true),
    ("cp875", "cp875", true),
    ("cp932", "cp932", true),
    ("cp949", "cp949", true),
    ("cp950", "cp950", true),
    ("euc_jis_2004", "euc_jis_2004", true),
    ("euc_jisx0213", "euc_jisx0213", true),
    ("euc_jp", "euc_jp", true),
    ("euc_kr", "euc_kr", true),
    ("gb18030", "gb18030", true),
    ("gb2312", "gb2312", true),
    ("gbk", "gbk", true),
    ("hex_codec", "hex", false),
    ("hp_roman8", "hp-roman8", true),
    ("hz", "hz", true),
    ("idna", "idna", true),
    ("iso2022_jp", "iso2022_jp", true),
    ("iso2022_jp_1", "iso2022_jp_1", true),
    ("iso2022_jp_2", "iso2022_jp_2", true),
    ("iso2022_jp_2004", "iso2022_jp_2004", true),
    ("iso2022_jp_3", "iso2022_jp_3", true),
    ("iso2022_jp_ext", "iso2022_jp_ext", true),
    ("iso2022_kr", "iso2022_kr", true),
    ("iso8859_1", "iso8859-1", true),
    ("iso8859_10", "iso8859-10", true),
    ("iso8859_11", "iso8859-11", true),
    ("iso8859_13", "iso8859-13", true),
    ("iso8859_14", "iso8859-14", true),
    ("iso8859_15", "iso8859-15", true),
    ("iso8859_16", "iso8859-16", true),
    ("iso8859_2", "iso8859-2", true),
    ("iso8859_3", "iso8859-3", true),
    ("iso8859_4", "iso8859-4", true),
    ("iso8859_5", "iso8859-5", true),
    ("iso8859_6", "iso8859-6", true),
    ("iso8859_7", "iso8859-7", true),
    ("iso8859_8", "iso8859-8", true),
    ("iso8859_9", "iso8859-9", true),
    ("johab", "johab", true),
    ("koi8_r", "koi8-r", true),
    ("koi8_t", "koi8-t", true),
    ("koi8_u", "koi8-u", true),
    ("kz1048", "kz1048", true),
    ("latin_1", "iso8859-1", true),
    ("mac_arabic", "mac-arabic", true),
    ("mac_croatian", "mac-croatian", true),
    ("mac_cyrillic", "mac-cyrillic", true),
    ("mac_farsi", "mac-farsi", true),
    ("mac_greek", "mac-greek", true),
    ("mac_iceland", "mac-iceland", true),
    ("mac_latin2", "mac-latin2", true),
    ("mac_roman", "mac-roman", true),
    ("mac_romanian", "mac-romanian", true),
    ("mac_turkish", "mac-turkish", true),
    ("palmos", "palmos", true),
    ("ptcp154", "ptcp154", true),
    ("punycode", "punycode", true),
    ("quopri_codec", "quopri", false),
    ("raw_unicode_escape", "raw-unicode-escape", true),
    ("rot_13", "rot-13", false),
    ("shift_jis", "shift_jis", true),
    ("shift_jis_2004", "shift_jis_2004", true),
    ("shift_jisx0213", "shift_jisx0213", true),
    ("tis_620", "tis-620", true),
    ("undefined", "undefined", true),
    ("unicode_escape", "unicode-escape", true),
    ("utf_16", "utf-16", true),
    ("utf_16_be", "utf-16-be", true),
    ("utf_16_le", "utf-16-le", true),
    ("utf_32", "utf-32", true),
    ("utf_32_be", "utf-32-be", true),
    ("utf_32_le", "utf-32-le", true),
    ("utf_7", "utf-7", true),
    ("utf_8", "utf-8", true),
    ("utf_8_sig", "utf-8-sig", true),
    ("uu_codec", "uu", false),
    ("zlib_codec", "zlib", false),
];

/// `encodings.aliases.aliases`. Generated from CPython 3.13.13.
pub(crate) const ALIASES: &[(&str, &str)] = &[
    ("646", "ascii"),
    ("ansi_x3.4_1968", "ascii"),
    ("ansi_x3_4_1968", "ascii"),
    ("ansi_x3.4_1986", "ascii"),
    ("cp367", "ascii"),
    ("csascii", "ascii"),
    ("ibm367", "ascii"),
    ("iso646_us", "ascii"),
    ("iso_646.irv_1991", "ascii"),
    ("iso_ir_6", "ascii"),
    ("us", "ascii"),
    ("us_ascii", "ascii"),
    ("base64", "base64_codec"),
    ("base_64", "base64_codec"),
    ("big5_tw", "big5"),
    ("csbig5", "big5"),
    ("big5_hkscs", "big5hkscs"),
    ("hkscs", "big5hkscs"),
    ("bz2", "bz2_codec"),
    ("037", "cp037"),
    ("csibm037", "cp037"),
    ("ebcdic_cp_ca", "cp037"),
    ("ebcdic_cp_nl", "cp037"),
    ("ebcdic_cp_us", "cp037"),
    ("ebcdic_cp_wt", "cp037"),
    ("ibm037", "cp037"),
    ("ibm039", "cp037"),
    ("1026", "cp1026"),
    ("csibm1026", "cp1026"),
    ("ibm1026", "cp1026"),
    ("1125", "cp1125"),
    ("ibm1125", "cp1125"),
    ("cp866u", "cp1125"),
    ("ruscii", "cp1125"),
    ("1140", "cp1140"),
    ("ibm1140", "cp1140"),
    ("1250", "cp1250"),
    ("windows_1250", "cp1250"),
    ("1251", "cp1251"),
    ("windows_1251", "cp1251"),
    ("1252", "cp1252"),
    ("windows_1252", "cp1252"),
    ("1253", "cp1253"),
    ("windows_1253", "cp1253"),
    ("1254", "cp1254"),
    ("windows_1254", "cp1254"),
    ("1255", "cp1255"),
    ("windows_1255", "cp1255"),
    ("1256", "cp1256"),
    ("windows_1256", "cp1256"),
    ("1257", "cp1257"),
    ("windows_1257", "cp1257"),
    ("1258", "cp1258"),
    ("windows_1258", "cp1258"),
    ("273", "cp273"),
    ("ibm273", "cp273"),
    ("csibm273", "cp273"),
    ("424", "cp424"),
    ("csibm424", "cp424"),
    ("ebcdic_cp_he", "cp424"),
    ("ibm424", "cp424"),
    ("437", "cp437"),
    ("cspc8codepage437", "cp437"),
    ("ibm437", "cp437"),
    ("500", "cp500"),
    ("csibm500", "cp500"),
    ("ebcdic_cp_be", "cp500"),
    ("ebcdic_cp_ch", "cp500"),
    ("ibm500", "cp500"),
    ("775", "cp775"),
    ("cspc775baltic", "cp775"),
    ("ibm775", "cp775"),
    ("850", "cp850"),
    ("cspc850multilingual", "cp850"),
    ("ibm850", "cp850"),
    ("852", "cp852"),
    ("cspcp852", "cp852"),
    ("ibm852", "cp852"),
    ("855", "cp855"),
    ("csibm855", "cp855"),
    ("ibm855", "cp855"),
    ("857", "cp857"),
    ("csibm857", "cp857"),
    ("ibm857", "cp857"),
    ("858", "cp858"),
    ("csibm858", "cp858"),
    ("ibm858", "cp858"),
    ("860", "cp860"),
    ("csibm860", "cp860"),
    ("ibm860", "cp860"),
    ("861", "cp861"),
    ("cp_is", "cp861"),
    ("csibm861", "cp861"),
    ("ibm861", "cp861"),
    ("862", "cp862"),
    ("cspc862latinhebrew", "cp862"),
    ("ibm862", "cp862"),
    ("863", "cp863"),
    ("csibm863", "cp863"),
    ("ibm863", "cp863"),
    ("864", "cp864"),
    ("csibm864", "cp864"),
    ("ibm864", "cp864"),
    ("865", "cp865"),
    ("csibm865", "cp865"),
    ("ibm865", "cp865"),
    ("866", "cp866"),
    ("csibm866", "cp866"),
    ("ibm866", "cp866"),
    ("869", "cp869"),
    ("cp_gr", "cp869"),
    ("csibm869", "cp869"),
    ("ibm869", "cp869"),
    ("932", "cp932"),
    ("ms932", "cp932"),
    ("mskanji", "cp932"),
    ("ms_kanji", "cp932"),
    ("windows_31j", "cp932"),
    ("949", "cp949"),
    ("ms949", "cp949"),
    ("uhc", "cp949"),
    ("950", "cp950"),
    ("ms950", "cp950"),
    ("jisx0213", "euc_jis_2004"),
    ("eucjis2004", "euc_jis_2004"),
    ("euc_jis2004", "euc_jis_2004"),
    ("eucjisx0213", "euc_jisx0213"),
    ("eucjp", "euc_jp"),
    ("ujis", "euc_jp"),
    ("u_jis", "euc_jp"),
    ("euckr", "euc_kr"),
    ("korean", "euc_kr"),
    ("ksc5601", "euc_kr"),
    ("ks_c_5601", "euc_kr"),
    ("ks_c_5601_1987", "euc_kr"),
    ("ksx1001", "euc_kr"),
    ("ks_x_1001", "euc_kr"),
    ("gb18030_2000", "gb18030"),
    ("chinese", "gb2312"),
    ("csiso58gb231280", "gb2312"),
    ("euc_cn", "gb2312"),
    ("euccn", "gb2312"),
    ("eucgb2312_cn", "gb2312"),
    ("gb2312_1980", "gb2312"),
    ("gb2312_80", "gb2312"),
    ("iso_ir_58", "gb2312"),
    ("936", "gbk"),
    ("cp936", "gbk"),
    ("ms936", "gbk"),
    ("hex", "hex_codec"),
    ("roman8", "hp_roman8"),
    ("r8", "hp_roman8"),
    ("csHPRoman8", "hp_roman8"),
    ("cp1051", "hp_roman8"),
    ("ibm1051", "hp_roman8"),
    ("hzgb", "hz"),
    ("hz_gb", "hz"),
    ("hz_gb_2312", "hz"),
    ("csiso2022jp", "iso2022_jp"),
    ("iso2022jp", "iso2022_jp"),
    ("iso_2022_jp", "iso2022_jp"),
    ("iso2022jp_1", "iso2022_jp_1"),
    ("iso_2022_jp_1", "iso2022_jp_1"),
    ("iso2022jp_2", "iso2022_jp_2"),
    ("iso_2022_jp_2", "iso2022_jp_2"),
    ("iso_2022_jp_2004", "iso2022_jp_2004"),
    ("iso2022jp_2004", "iso2022_jp_2004"),
    ("iso2022jp_3", "iso2022_jp_3"),
    ("iso_2022_jp_3", "iso2022_jp_3"),
    ("iso2022jp_ext", "iso2022_jp_ext"),
    ("iso_2022_jp_ext", "iso2022_jp_ext"),
    ("csiso2022kr", "iso2022_kr"),
    ("iso2022kr", "iso2022_kr"),
    ("iso_2022_kr", "iso2022_kr"),
    ("csisolatin6", "iso8859_10"),
    ("iso_8859_10", "iso8859_10"),
    ("iso_8859_10_1992", "iso8859_10"),
    ("iso_ir_157", "iso8859_10"),
    ("l6", "iso8859_10"),
    ("latin6", "iso8859_10"),
    ("thai", "iso8859_11"),
    ("iso_8859_11", "iso8859_11"),
    ("iso_8859_11_2001", "iso8859_11"),
    ("iso_8859_13", "iso8859_13"),
    ("l7", "iso8859_13"),
    ("latin7", "iso8859_13"),
    ("iso_8859_14", "iso8859_14"),
    ("iso_8859_14_1998", "iso8859_14"),
    ("iso_celtic", "iso8859_14"),
    ("iso_ir_199", "iso8859_14"),
    ("l8", "iso8859_14"),
    ("latin8", "iso8859_14"),
    ("iso_8859_15", "iso8859_15"),
    ("l9", "iso8859_15"),
    ("latin9", "iso8859_15"),
    ("iso_8859_16", "iso8859_16"),
    ("iso_8859_16_2001", "iso8859_16"),
    ("iso_ir_226", "iso8859_16"),
    ("l10", "iso8859_16"),
    ("latin10", "iso8859_16"),
    ("csisolatin2", "iso8859_2"),
    ("iso_8859_2", "iso8859_2"),
    ("iso_8859_2_1987", "iso8859_2"),
    ("iso_ir_101", "iso8859_2"),
    ("l2", "iso8859_2"),
    ("latin2", "iso8859_2"),
    ("csisolatin3", "iso8859_3"),
    ("iso_8859_3", "iso8859_3"),
    ("iso_8859_3_1988", "iso8859_3"),
    ("iso_ir_109", "iso8859_3"),
    ("l3", "iso8859_3"),
    ("latin3", "iso8859_3"),
    ("csisolatin4", "iso8859_4"),
    ("iso_8859_4", "iso8859_4"),
    ("iso_8859_4_1988", "iso8859_4"),
    ("iso_ir_110", "iso8859_4"),
    ("l4", "iso8859_4"),
    ("latin4", "iso8859_4"),
    ("csisolatincyrillic", "iso8859_5"),
    ("cyrillic", "iso8859_5"),
    ("iso_8859_5", "iso8859_5"),
    ("iso_8859_5_1988", "iso8859_5"),
    ("iso_ir_144", "iso8859_5"),
    ("arabic", "iso8859_6"),
    ("asmo_708", "iso8859_6"),
    ("csisolatinarabic", "iso8859_6"),
    ("ecma_114", "iso8859_6"),
    ("iso_8859_6", "iso8859_6"),
    ("iso_8859_6_1987", "iso8859_6"),
    ("iso_ir_127", "iso8859_6"),
    ("csisolatingreek", "iso8859_7"),
    ("ecma_118", "iso8859_7"),
    ("elot_928", "iso8859_7"),
    ("greek", "iso8859_7"),
    ("greek8", "iso8859_7"),
    ("iso_8859_7", "iso8859_7"),
    ("iso_8859_7_1987", "iso8859_7"),
    ("iso_ir_126", "iso8859_7"),
    ("csisolatinhebrew", "iso8859_8"),
    ("hebrew", "iso8859_8"),
    ("iso_8859_8", "iso8859_8"),
    ("iso_8859_8_1988", "iso8859_8"),
    ("iso_ir_138", "iso8859_8"),
    ("csisolatin5", "iso8859_9"),
    ("iso_8859_9", "iso8859_9"),
    ("iso_8859_9_1989", "iso8859_9"),
    ("iso_ir_148", "iso8859_9"),
    ("l5", "iso8859_9"),
    ("latin5", "iso8859_9"),
    ("cp1361", "johab"),
    ("ms1361", "johab"),
    ("cskoi8r", "koi8_r"),
    ("kz_1048", "kz1048"),
    ("rk1048", "kz1048"),
    ("strk1048_2002", "kz1048"),
    ("8859", "latin_1"),
    ("cp819", "latin_1"),
    ("csisolatin1", "latin_1"),
    ("ibm819", "latin_1"),
    ("iso8859", "latin_1"),
    ("iso8859_1", "latin_1"),
    ("iso_8859_1", "latin_1"),
    ("iso_8859_1_1987", "latin_1"),
    ("iso_ir_100", "latin_1"),
    ("l1", "latin_1"),
    ("latin", "latin_1"),
    ("latin1", "latin_1"),
    ("maccyrillic", "mac_cyrillic"),
    ("macgreek", "mac_greek"),
    ("maciceland", "mac_iceland"),
    ("maccentraleurope", "mac_latin2"),
    ("mac_centeuro", "mac_latin2"),
    ("maclatin2", "mac_latin2"),
    ("macintosh", "mac_roman"),
    ("macroman", "mac_roman"),
    ("macturkish", "mac_turkish"),
    ("ansi", "mbcs"),
    ("dbcs", "mbcs"),
    ("csptcp154", "ptcp154"),
    ("pt154", "ptcp154"),
    ("cp154", "ptcp154"),
    ("cyrillic_asian", "ptcp154"),
    ("quopri", "quopri_codec"),
    ("quoted_printable", "quopri_codec"),
    ("quotedprintable", "quopri_codec"),
    ("rot13", "rot_13"),
    ("csshiftjis", "shift_jis"),
    ("shiftjis", "shift_jis"),
    ("sjis", "shift_jis"),
    ("s_jis", "shift_jis"),
    ("shiftjis2004", "shift_jis_2004"),
    ("sjis_2004", "shift_jis_2004"),
    ("s_jis_2004", "shift_jis_2004"),
    ("shiftjisx0213", "shift_jisx0213"),
    ("sjisx0213", "shift_jisx0213"),
    ("s_jisx0213", "shift_jisx0213"),
    ("tis620", "tis_620"),
    ("tis_620_0", "tis_620"),
    ("tis_620_2529_0", "tis_620"),
    ("tis_620_2529_1", "tis_620"),
    ("iso_ir_166", "tis_620"),
    ("u16", "utf_16"),
    ("utf16", "utf_16"),
    ("unicodebigunmarked", "utf_16_be"),
    ("utf_16be", "utf_16_be"),
    ("unicodelittleunmarked", "utf_16_le"),
    ("utf_16le", "utf_16_le"),
    ("u32", "utf_32"),
    ("utf32", "utf_32"),
    ("utf_32be", "utf_32_be"),
    ("utf_32le", "utf_32_le"),
    ("u7", "utf_7"),
    ("utf7", "utf_7"),
    ("unicode_1_1_utf_7", "utf_7"),
    ("u8", "utf_8"),
    ("utf", "utf_8"),
    ("utf8", "utf_8"),
    ("utf8_ucs2", "utf_8"),
    ("utf8_ucs4", "utf_8"),
    ("cp65001", "utf_8"),
    ("uu", "uu_codec"),
    ("zip", "zlib_codec"),
    ("zlib", "zlib_codec"),
    ("x_mac_japanese", "shift_jis"),
    ("x_mac_korean", "euc_kr"),
    ("x_mac_simp_chinese", "gb2312"),
    ("x_mac_trad_chinese", "big5"),
];
