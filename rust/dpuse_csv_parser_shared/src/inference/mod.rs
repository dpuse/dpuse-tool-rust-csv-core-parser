//! Type inference for delimited text: what each value is, and what a column of them is. A port of the TypeScript in
//! `dpuse-engine/src/dataTypes`, which stays the reference. Both must give the results in
//! `dpuse-engine/tests/fixtures/inferenceCases.json`, so a change to either is made to both.

pub mod classification;
mod codes;
pub mod column_profile;
pub mod column_tally;
pub mod conversion;
mod currency_names;
mod distinct_sketch;
mod javascript;
pub mod numeric;
pub mod temporal;
pub mod text_formats;
mod unicode_tables;
pub mod value_distribution;

#[cfg(test)]
pub(crate) mod tests;

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DecimalSeparatorId {
    Comma,
    Point,
}

impl DecimalSeparatorId {
    pub fn as_char(self) -> char {
        match self {
            DecimalSeparatorId::Comma => ',',
            DecimalSeparatorId::Point => '.',
        }
    }

    pub fn from_char(character: char) -> Option<DecimalSeparatorId> {
        match character {
            ',' => Some(DecimalSeparatorId::Comma),
            '.' => Some(DecimalSeparatorId::Point),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DateOrderId {
    DayFirst,
    MonthFirst,
}

impl DateOrderId {
    pub fn as_str(self) -> &'static str {
        match self {
            DateOrderId::DayFirst => "dayFirst",
            DateOrderId::MonthFirst => "monthFirst",
        }
    }
}

/// How a value is written, such as '99.99' or 'XX-9999'. A plain number's is its digits and its '.', which its two
/// lengths say in full. So it is kept as those and written out only when its text is needed, because writing the text
/// for every number of a file was most of the cost of counting its format.
#[derive(Clone, Debug, PartialEq)]
pub enum FormatId {
    PlainNumber { written_length: u8, fraction_digit_count: u8 },
    Text(String),
}

impl FormatId {
    pub fn to_text(&self) -> std::borrow::Cow<'_, str> {
        match self {
            FormatId::PlainNumber { written_length, fraction_digit_count } => {
                std::borrow::Cow::Owned(numeric::build_plain_number_format_id(usize::from(*written_length), usize::from(*fraction_digit_count)))
            }
            FormatId::Text(text) => std::borrow::Cow::Borrowed(text),
        }
    }
}

/// What a value was read as. The text of each is the type key the TypeScript audit counts by.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TypeKey {
    Boolean,
    NumericBigint,
    NumericDecimal,
    NumericInteger,
    StringPlain,
    TemporalDate,
    TemporalDateTime,
    TemporalTime,
}

impl TypeKey {
    pub fn as_str(self) -> &'static str {
        match self {
            TypeKey::Boolean => "boolean",
            TypeKey::NumericBigint => "numeric.bigint",
            TypeKey::NumericDecimal => "numeric.decimal",
            TypeKey::NumericInteger => "numeric.integer",
            TypeKey::StringPlain => "string.plain",
            TypeKey::TemporalDate => "temporal.date",
            TypeKey::TemporalDateTime => "temporal.dateTime",
            TypeKey::TemporalTime => "temporal.time",
        }
    }

    pub fn data_type(self) -> DataTypeId {
        match self {
            TypeKey::Boolean => DataTypeId::Boolean,
            TypeKey::NumericBigint | TypeKey::NumericDecimal | TypeKey::NumericInteger => DataTypeId::Numeric,
            TypeKey::StringPlain => DataTypeId::String,
            TypeKey::TemporalDate | TypeKey::TemporalDateTime | TypeKey::TemporalTime => DataTypeId::Temporal,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DataTypeId {
    Boolean,
    Numeric,
    String,
    Temporal,
    Unknown,
}

impl DataTypeId {
    pub fn as_str(self) -> &'static str {
        match self {
            DataTypeId::Boolean => "boolean",
            DataTypeId::Numeric => "numeric",
            DataTypeId::String => "string",
            DataTypeId::Temporal => "temporal",
            DataTypeId::Unknown => "unknown",
        }
    }
}

// ── Whitespace ─ The characters JavaScript's 'trim' and '\s' take as whitespace, which `inferenceCases.json` lists as
// 'whitespaceCodePoints'. Rust's own `trim` and `char::is_whitespace` take another set: they also take U+0085 and
// leave U+FEFF. So text is never trimmed or split with them here.

pub fn is_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{9}'..='\u{D}' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

pub fn trim(text: &str) -> &str {
    trim_end(trim_start(text))
}

pub fn trim_start(text: &str) -> &str {
    text.trim_start_matches(is_whitespace)
}

pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(is_whitespace)
}

/// Whether two keys are the same. Nearly every key comes from one place in the code, so two that are the same are
/// usually the same text in memory, which is told without reading it.
pub(crate) fn is_same_key(left: &'static str, right: &'static str) -> bool {
    std::ptr::eq(left, right) || left == right
}

// ── JavaScript ─ What the TypeScript gets from the language itself, done the same way here.

/// The length JavaScript gives text, which counts a character outside the first 65,536 as two.
pub(crate) fn utf16_length(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { text.chars().map(char::len_utf16).sum() }
}

/// What JavaScript's 'Number' gives for text with no space around it: a decimal number with an optional sign, fraction
/// and exponent, a whole number in hexadecimal, octal or binary, or 'Infinity'. Anything else is not a number. Rust's
/// own parser also takes 'inf' and 'nan', so the text is checked before it is read.
pub(crate) fn js_number(text: &str) -> f64 {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return 0.0;
    }
    if bytes.len() > 2 && bytes[0] == b'0' {
        let radix = match bytes[1] {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            b'b' | b'B' => 2,
            _ => 0,
        };
        if radix != 0 {
            let mut value = 0.0_f64;
            for &byte in &bytes[2..] {
                match (byte as char).to_digit(radix) {
                    Some(digit) => value = value * f64::from(radix) + f64::from(digit),
                    None => return f64::NAN,
                }
            }
            return value;
        }
    }
    let unsigned = match bytes[0] {
        b'+' | b'-' => &bytes[1..],
        _ => bytes,
    };
    if unsigned == b"Infinity" {
        return if bytes[0] == b'-' { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    if is_decimal_literal(unsigned) { text.parse::<f64>().unwrap_or(f64::NAN) } else { f64::NAN }
}

// Digits with an optional '.' among them, then an optional exponent. At least one digit before the exponent.
fn is_decimal_literal(bytes: &[u8]) -> bool {
    let mut index = 0;
    let mut digit_count = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
        digit_count += 1;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            digit_count += 1;
        }
    }
    if digit_count == 0 {
        return false;
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
            index += 1;
        }
        let exponent_start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == exponent_start {
            return false;
        }
    }
    index == bytes.len()
}

pub(crate) fn is_ascii_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// A whole number JavaScript holds exactly as a number.
pub(crate) fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER
}

pub(crate) const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

// ── Characters ─ What JavaScript takes a character for. Rust's own case mapping follows another version of Unicode, so
// characters outside ASCII are looked up in a table taken from JavaScript.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CharacterClass {
    CaselessLetter,
    Digit,
    LowerLetter,
    Other,
    UpperLetter,
}

pub(crate) fn classify_character(character: char) -> CharacterClass {
    if character.is_ascii() {
        return match character {
            '0'..='9' => CharacterClass::Digit,
            'A'..='Z' => CharacterClass::UpperLetter,
            'a'..='z' => CharacterClass::LowerLetter,
            _ => CharacterClass::Other,
        };
    }
    let code_point = character as u32;
    let index = unicode_tables::CHARACTER_KIND_RANGES.partition_point(|&(_, end, _)| end < code_point);
    let Some(&(start, _, kind)) = unicode_tables::CHARACTER_KIND_RANGES.get(index).filter(|&&(start, _, _)| start <= code_point) else {
        return CharacterClass::Other;
    };
    let is_first_of_pair = (code_point - start) % 2 == 0;
    match kind {
        unicode_tables::CharacterKind::Digit => CharacterClass::Digit,
        unicode_tables::CharacterKind::Letter => CharacterClass::CaselessLetter,
        unicode_tables::CharacterKind::Lower => CharacterClass::LowerLetter,
        unicode_tables::CharacterKind::Upper => CharacterClass::UpperLetter,
        unicode_tables::CharacterKind::LowerUpper if is_first_of_pair => CharacterClass::LowerLetter,
        unicode_tables::CharacterKind::LowerUpper => CharacterClass::UpperLetter,
        unicode_tables::CharacterKind::UpperLower if is_first_of_pair => CharacterClass::UpperLetter,
        unicode_tables::CharacterKind::UpperLower => CharacterClass::LowerLetter,
    }
}
