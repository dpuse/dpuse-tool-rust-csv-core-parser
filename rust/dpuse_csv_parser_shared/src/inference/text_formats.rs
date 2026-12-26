//! Text subtypes, such as an email address or a card number, as `textFormats.ts` checks them. The TypeScript uses
//! patterns, the browser's URL parser and `JSON.parse`. Each is written out here by hand and gives the same answer.

use super::codes::{COUNTRY_ALPHA_2_CODES, COUNTRY_ALPHA_3_CODES, LANGUAGE_CODES, is_listed};
use super::currency_names::is_currency_code;
use super::{is_whitespace, utf16_length};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TextFormatId {
    CountryCode,
    CurrencyCode,
    Email,
    HexColor,
    Iban,
    IpRange,
    Ipv4,
    Ipv6,
    Isbn,
    Json,
    LanguageCode,
    MacAddress,
    PaymentCard,
    Ulid,
    Url,
    Uuid,
}

impl TextFormatId {
    /// The text subtype with this id, such as 'email'. None for 'plain' and for the subtypes of other types.
    pub fn from_id(id: &str) -> Option<TextFormatId> {
        TEXT_FORMAT_IDS.into_iter().find(|text_format_id| text_format_id.as_str() == id)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TextFormatId::CountryCode => "countryCode",
            TextFormatId::CurrencyCode => "currencyCode",
            TextFormatId::Email => "email",
            TextFormatId::HexColor => "hexColor",
            TextFormatId::Iban => "iban",
            TextFormatId::IpRange => "ipRange",
            TextFormatId::Ipv4 => "ipv4",
            TextFormatId::Ipv6 => "ipv6",
            TextFormatId::Isbn => "isbn",
            TextFormatId::Json => "json",
            TextFormatId::LanguageCode => "languageCode",
            TextFormatId::MacAddress => "macAddress",
            TextFormatId::PaymentCard => "paymentCard",
            TextFormatId::Ulid => "ulid",
            TextFormatId::Url => "url",
            TextFormatId::Uuid => "uuid",
        }
    }

    /// The type key a column of this subtype counts its values under, such as 'string.email'.
    pub fn type_key(self) -> &'static str {
        match self {
            TextFormatId::CountryCode => "string.countryCode",
            TextFormatId::CurrencyCode => "string.currencyCode",
            TextFormatId::Email => "string.email",
            TextFormatId::HexColor => "string.hexColor",
            TextFormatId::Iban => "string.iban",
            TextFormatId::IpRange => "string.ipRange",
            TextFormatId::Ipv4 => "string.ipv4",
            TextFormatId::Ipv6 => "string.ipv6",
            TextFormatId::Isbn => "string.isbn",
            TextFormatId::Json => "string.json",
            TextFormatId::LanguageCode => "string.languageCode",
            TextFormatId::MacAddress => "string.macAddress",
            TextFormatId::PaymentCard => "string.paymentCard",
            TextFormatId::Ulid => "string.ulid",
            TextFormatId::Url => "string.url",
            TextFormatId::Uuid => "string.uuid",
        }
    }

    /// Formats that can be written as digits alone, which are read as numbers before any text is checked.
    pub fn is_digit_format(self) -> bool {
        matches!(self, TextFormatId::Isbn | TextFormatId::PaymentCard)
    }

    /// The text subtypes whose values come from a known list of codes, so the column holds categories.
    pub fn is_code_format(self) -> bool {
        matches!(self, TextFormatId::CountryCode | TextFormatId::CurrencyCode | TextFormatId::LanguageCode)
    }
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

/// The order a column takes them in when its values fit more than one, most specific first. A currency code comes
/// before a country code because 'BTN', 'MKD' and 'SLE' are both, and a column of them is more often money.
pub const TEXT_FORMAT_IDS: [TextFormatId; 16] = [
    TextFormatId::Uuid,
    TextFormatId::Ulid,
    TextFormatId::MacAddress,
    TextFormatId::Ipv4,
    TextFormatId::Ipv6,
    TextFormatId::IpRange,
    TextFormatId::Iban,
    TextFormatId::Isbn,
    TextFormatId::PaymentCard,
    TextFormatId::HexColor,
    TextFormatId::Email,
    TextFormatId::Url,
    TextFormatId::Json,
    TextFormatId::CurrencyCode,
    TextFormatId::CountryCode,
    TextFormatId::LanguageCode,
];

const MAX_EMAIL_LENGTH: usize = 254; // The longest address mail servers accept.
const MAX_URL_LENGTH: usize = 2048;
const MAX_IPV4_PREFIX_LENGTH: u32 = 32;
const MAX_IPV6_PREFIX_LENGTH: u32 = 128;

// JavaScript's patterns that ignore case also take these two characters for the letters they fold to.
const KELVIN_SIGN: char = '\u{212A}'; // Taken as 'K'.
const LONG_S: char = '\u{17F}'; // Taken as 'S'.

// The number ranges real cards start with, each as its first and last prefix: Visa, Mastercard, American Express,
// Diners Club, JCB, Discover and UnionPay. A random number that passes the check digit is far less likely to start this
// way too.
const PAYMENT_CARD_PREFIX_RANGES: [(u32, u32); 13] =
    [(4, 4), (51, 55), (2221, 2720), (34, 34), (37, 37), (300, 305), (36, 36), (38, 39), (35, 35), (6011, 6011), (644, 649), (65, 65), (62, 62)];

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

/// Each check rules a value out by its length or first character where it can, because most values fit none of them.
pub fn is_text_format_value(trimmed_value: &str, text_format_id: TextFormatId) -> bool {
    match text_format_id {
        // Capitals only, as ISO writes them, so the words 'and' and 'can' are not countries.
        TextFormatId::CountryCode => match trimmed_value.len() {
            2 => is_listed(&COUNTRY_ALPHA_2_CODES, trimmed_value),
            3 => is_listed(&COUNTRY_ALPHA_3_CODES, trimmed_value),
            _ => false,
        },
        TextFormatId::CurrencyCode => trimmed_value.len() == 3 && is_currency_code(trimmed_value),
        TextFormatId::Email => is_email(trimmed_value),
        TextFormatId::HexColor => is_hex_color(trimmed_value),
        TextFormatId::Iban => is_iban(trimmed_value),
        TextFormatId::IpRange => is_ip_range(trimmed_value),
        TextFormatId::Ipv4 => is_ipv4(trimmed_value),
        TextFormatId::Ipv6 => is_ipv6(trimmed_value),
        TextFormatId::Isbn => is_isbn(trimmed_value),
        TextFormatId::Json => is_json(trimmed_value),
        TextFormatId::LanguageCode => is_language_code(trimmed_value),
        TextFormatId::MacAddress => is_mac_address(trimmed_value),
        TextFormatId::PaymentCard => is_payment_card(trimmed_value),
        TextFormatId::Ulid => is_ulid(trimmed_value),
        TextFormatId::Url => is_url(trimmed_value),
        TextFormatId::Uuid => is_uuid(trimmed_value),
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Identifiers

// A '#' and three, four, six or eight hexadecimal digits.
fn is_hex_color(trimmed_value: &str) -> bool {
    let bytes = trimmed_value.as_bytes();
    bytes.first() == Some(&b'#') && matches!(bytes.len(), 4 | 5 | 7 | 9) && bytes[1..].iter().all(u8::is_ascii_hexdigit)
}

// Six pairs of hexadecimal digits with the same separator throughout, ':' or '-'.
fn is_mac_address(trimmed_value: &str) -> bool {
    let bytes = trimmed_value.as_bytes();
    if bytes.len() != 17 || (bytes[2] != b':' && bytes[2] != b'-') {
        return false;
    }
    bytes.iter().enumerate().all(|(index, byte)| if index % 3 == 2 { *byte == bytes[2] } else { byte.is_ascii_hexdigit() })
}

// Crockford base 32, which leaves out I, L, O and U.
fn is_ulid(trimmed_value: &str) -> bool {
    let is_ulid_character = |character: char| match character {
        KELVIN_SIGN | LONG_S => true,
        _ => character.is_ascii_alphanumeric() && !matches!(character.to_ascii_uppercase(), 'I' | 'L' | 'O' | 'U'),
    };
    let mut characters = trimmed_value.chars();
    matches!(characters.next(), Some('0'..='7')) && characters.clone().count() == 25 && characters.all(is_ulid_character)
}

// Hexadecimal digits in groups of 8, 4, 4, 4 and 12, with a '-' between them.
fn is_uuid(trimmed_value: &str) -> bool {
    let bytes = trimmed_value.as_bytes();
    bytes.len() == 36 && bytes.iter().enumerate().all(|(index, byte)| if matches!(index, 8 | 13 | 18 | 23) { *byte == b'-' } else { byte.is_ascii_hexdigit() })
}

// ── Checked Numbers

// Often written in groups of four, such as 'GB82 WEST 1234 5698 7654 32'. The check digits make a chance match very
// unlikely: the code read as one number, with its first four characters moved to the end, leaves 1 when divided by 97.
fn is_iban(trimmed_value: &str) -> bool {
    let mut iban: Vec<u8> = Vec::with_capacity(trimmed_value.len());
    for character in trimmed_value.chars() {
        // JavaScript's upper case of each of these characters is ASCII letters. No other character outside ASCII has one.
        let upper_text = match character {
            ' ' => continue,
            'ß' => "SS",
            'ı' => "I",
            LONG_S => "S",
            'ﬀ' => "FF",
            'ﬁ' => "FI",
            'ﬂ' => "FL",
            'ﬃ' => "FFI",
            'ﬄ' => "FFL",
            'ﬅ' | 'ﬆ' => "ST",
            _ if character.is_ascii() => {
                iban.push((character as u8).to_ascii_uppercase());
                continue;
            }
            _ => return false,
        };
        iban.extend_from_slice(upper_text.as_bytes());
    }
    let is_shaped = (15..=34).contains(&iban.len())
        && iban[..2].iter().all(u8::is_ascii_uppercase)
        && iban[2..4].iter().all(u8::is_ascii_digit)
        && iban[4..].iter().all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase());
    if !is_shaped {
        return false;
    }
    let mut remainder: u32 = 0;
    for &byte in iban[4..].iter().chain(&iban[..4]) {
        let value = if byte.is_ascii_digit() { u32::from(byte - b'0') } else { u32::from(byte - b'A') + 10 }; // A digit is itself, and A to Z are 10 to 35.
        remainder = (remainder * if value > 9 { 100 } else { 10 } + value) % 97;
    }
    remainder == 1
}

// Often written with hyphens, such as '978-0-306-40615-7'. ISBN-10 weighs its digits 10 down to 1 and ISBN-13
// alternates 1 and 3, and the totals divide by 11 and 10.
fn is_isbn(trimmed_value: &str) -> bool {
    let Some(isbn) = remove_spaces_and_hyphens(trimmed_value, 13) else {
        return false;
    };
    let digit = |byte: u8| u32::from(byte - b'0');
    if isbn.len() == 13 && isbn.iter().all(u8::is_ascii_digit) && isbn[0] == b'9' && isbn[1] == b'7' && (isbn[2] == b'8' || isbn[2] == b'9') {
        return isbn.iter().enumerate().map(|(index, &byte)| digit(byte) * if index % 2 == 0 { 1 } else { 3 }).sum::<u32>() % 10 == 0;
    }
    if isbn.len() != 10 || !isbn[..9].iter().all(u8::is_ascii_digit) || !(isbn[9].is_ascii_digit() || isbn[9] == b'X') {
        return false;
    }
    // An 'X' in the last place of an ISBN-10 stands for 10.
    isbn.iter().enumerate().map(|(index, &byte)| if byte == b'X' { 10 } else { digit(byte) } * (10 - index as u32)).sum::<u32>() % 11 == 0
}

// Often written in groups, such as '4111 1111 1111 1111'. The Luhn check digit catches most mistyped numbers, but one
// random number in ten passes it, so the number must also start the way real cards do.
fn is_payment_card(trimmed_value: &str) -> bool {
    let Some(card_number) = remove_spaces_and_hyphens(trimmed_value, 19) else {
        return false;
    };
    if !(13..=19).contains(&card_number.len()) || !card_number.iter().all(u8::is_ascii_digit) || !has_payment_card_prefix(&card_number) {
        return false;
    }
    let mut total = 0;
    for (index, &byte) in card_number.iter().rev().enumerate() {
        let digit = u32::from(byte - b'0'); // Counted from the right, where the check digit is.
        let doubled_digit = digit * 2;
        let luhn_digit = if doubled_digit > 9 { doubled_digit - 9 } else { doubled_digit }; // A doubled digit over 9 has its two digits added.
        total += if index % 2 == 0 { digit } else { luhn_digit }; // Every second digit is doubled.
    }
    total % 10 == 0
}

fn has_payment_card_prefix(card_number: &[u8]) -> bool {
    PAYMENT_CARD_PREFIX_RANGES.iter().any(|&(first_prefix, last_prefix)| {
        let prefix_length = if first_prefix >= 1000 { 4 } else if first_prefix >= 100 { 3 } else if first_prefix >= 10 { 2 } else { 1 };
        let prefix = card_number[..prefix_length].iter().fold(0, |prefix, &byte| prefix * 10 + u32::from(byte - b'0'));
        prefix >= first_prefix && prefix <= last_prefix
    })
}

// The value without its spaces and hyphens, or None when what is left is not ASCII or is longer than any value that
// fits.
fn remove_spaces_and_hyphens(trimmed_value: &str, max_length: usize) -> Option<Vec<u8>> {
    let mut kept = Vec::with_capacity(max_length);
    for character in trimmed_value.chars() {
        if character == '-' || is_whitespace(character) {
            continue;
        }
        if !character.is_ascii() || kept.len() == max_length {
            return None;
        }
        kept.push(character as u8);
    }
    Some(kept)
}

// ── Addresses

fn is_ip_range(trimmed_value: &str) -> bool {
    let Some((address, prefix_text)) = trimmed_value.split_once('/') else {
        return false;
    };
    if address.is_empty() || !(1..=3).contains(&prefix_text.len()) || !prefix_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let prefix_length: u32 = prefix_text.parse().unwrap_or(u32::MAX);
    if is_ipv4(address) { prefix_length <= MAX_IPV4_PREFIX_LENGTH } else { is_ipv6(address) && prefix_length <= MAX_IPV6_PREFIX_LENGTH }
}

// Four numbers from 0 to 255, such as '192.168.0.1', with no leading zero.
fn is_ipv4(trimmed_value: &str) -> bool {
    if utf16_length(trimmed_value) > 15 {
        return false;
    }
    let is_part = |part: &str| {
        let bytes = part.as_bytes();
        let is_digits = !bytes.is_empty() && bytes.len() <= 3 && bytes.iter().all(u8::is_ascii_digit);
        is_digits && (bytes.len() == 1 || bytes[0] != b'0') && part.parse::<u32>().is_ok_and(|number| number <= 255)
    };
    let mut part_count = 0;
    trimmed_value.split('.').all(|part| {
        part_count += 1;
        is_part(part)
    }) && part_count == 4
}

// The TypeScript gives the address to the browser's URL parser. Its rules for an IPv6 address are followed here: up to
// eight groups of one to four hexadecimal digits, one '::' standing for the groups left out, and optionally an IPv4
// address in place of the last two groups.
fn is_ipv6(trimmed_value: &str) -> bool {
    let bytes = trimmed_value.as_bytes();
    if !(2..=45).contains(&bytes.len()) || !bytes.contains(&b':') || !bytes.iter().all(|byte| byte.is_ascii_hexdigit() || *byte == b'.' || *byte == b':') {
        return false;
    }
    let at = |pointer: usize| bytes.get(pointer).copied();
    let mut piece_index = 0;
    let mut is_compressed = false;
    let mut pointer = 0;
    if at(0) == Some(b':') {
        if at(1) != Some(b':') {
            return false;
        }
        pointer = 2;
        piece_index = 1;
        is_compressed = true;
    }
    while pointer < bytes.len() {
        if piece_index == 8 {
            return false;
        }
        if bytes[pointer] == b':' {
            if is_compressed {
                return false;
            }
            pointer += 1;
            piece_index += 1;
            is_compressed = true;
            continue;
        }
        let mut length = 0;
        while length < 4 && at(pointer).is_some_and(|byte| byte.is_ascii_hexdigit()) {
            pointer += 1;
            length += 1;
        }
        match at(pointer) {
            Some(b'.') => {
                if length == 0 || piece_index > 6 {
                    return false;
                }
                return is_ipv6_tail_ipv4(&bytes[pointer - length..]) && (is_compressed || piece_index == 6);
            }
            Some(b':') => {
                pointer += 1;
                if pointer == bytes.len() {
                    return false;
                }
            }
            Some(_) => return false,
            None => {}
        }
        piece_index += 1;
    }
    is_compressed || piece_index == 8
}

// The IPv4 address an IPv6 address can end with: four numbers up to 255, with no leading zero on a number of two or
// more digits.
fn is_ipv6_tail_ipv4(bytes: &[u8]) -> bool {
    let mut numbers_seen = 0;
    let mut pointer = 0;
    while pointer < bytes.len() {
        if numbers_seen > 0 {
            if bytes[pointer] != b'.' || numbers_seen >= 4 {
                return false;
            }
            pointer += 1;
        }
        if !bytes.get(pointer).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        let mut piece: Option<u32> = None;
        while let Some(byte) = bytes.get(pointer).filter(|byte| byte.is_ascii_digit()) {
            let number = u32::from(byte - b'0');
            piece = match piece {
                None => Some(number),
                Some(0) => return false,
                Some(piece) => Some(piece * 10 + number),
            };
            if piece.is_some_and(|piece| piece > 255) {
                return false;
            }
            pointer += 1;
        }
        numbers_seen += 1;
    }
    numbers_seen == 4
}

// One '@' between a name and a domain of at least two parts, such as 'ada@example.com'. Mail servers accept far more
// than this, but a stricter check would turn away real addresses.
fn is_email(trimmed_value: &str) -> bool {
    if utf16_length(trimmed_value) > MAX_EMAIL_LENGTH || trimmed_value.chars().any(is_whitespace) {
        return false;
    }
    let Some((name, domain)) = trimmed_value.split_once('@') else {
        return false;
    };
    if name.is_empty() || domain.contains('@') {
        return false;
    }
    let mut part_count = 0;
    domain.split('.').all(|part| {
        part_count += 1;
        !part.is_empty()
    }) && part_count >= 2
}

// A web address with its scheme, such as 'https://dpuse.app', or one starting 'www.'. A bare name such as 'report.pdf'
// is not one, because it cannot be told apart from a file name.
fn is_url(trimmed_value: &str) -> bool {
    if utf16_length(trimmed_value) > MAX_URL_LENGTH {
        return false;
    }
    let bytes = trimmed_value.as_bytes();
    let starts_with = |start: &[u8]| bytes.len() >= start.len() && bytes[..start.len()].eq_ignore_ascii_case(start);
    // A host, then anything without a space.
    let is_host_and_rest = |rest: &str| {
        let mut characters = rest.chars();
        characters.next().is_some_and(|character| !is_whitespace(character) && !matches!(character, '#' | '/' | '?')) && !characters.any(is_whitespace)
    };
    if starts_with(b"http") {
        let rest = &trimmed_value[4..];
        let rest = rest.strip_prefix(['s', 'S', LONG_S]).filter(|rest| rest.starts_with("://")).unwrap_or(rest);
        return rest.strip_prefix("://").is_some_and(is_host_and_rest);
    }
    if starts_with(b"ftp") {
        return trimmed_value[3..].strip_prefix("://").is_some_and(is_host_and_rest);
    }
    if !starts_with(b"www.") || !is_host_and_rest(&trimmed_value[4..]) {
        return false;
    }
    // A name after 'www.' needs a dot of its own, as in 'www.example.com'.
    let host = trimmed_value[4..].split(['#', '/', '?']).next().unwrap_or("");
    host.contains('.')
}

// ── Codes

// Such as 'en', 'en-GB' or 'pt_BR'. Small letters only, as language tags write them, so country codes such as 'DE'
// are not languages. A region after the language must be a country.
fn is_language_code(trimmed_value: &str) -> bool {
    let bytes = trimmed_value.as_bytes();
    if !trimmed_value.get(..2).is_some_and(|language| is_listed(&LANGUAGE_CODES, language)) {
        return false;
    }
    bytes.len() == 2 || (bytes.len() == 5 && (bytes[2] == b'-' || bytes[2] == b'_') && trimmed_value.get(3..).is_some_and(|region| is_listed(&COUNTRY_ALPHA_2_CODES, region)))
}

// ── JSON

// Only objects and arrays, because a lone number, word or quoted string is valid JSON too. The TypeScript asks
// `JSON.parse`, whose grammar is followed here without building anything.
fn is_json(trimmed_value: &str) -> bool {
    let bytes = trimmed_value.as_bytes();
    let is_object = bytes.first() == Some(&b'{') && bytes.last() == Some(&b'}');
    let is_array = bytes.first() == Some(&b'[') && bytes.last() == Some(&b']');
    (is_object || is_array) && JsonReader { bytes, pointer: 0 }.is_document()
}

struct JsonReader<'a> {
    bytes: &'a [u8],
    pointer: usize,
}

impl JsonReader<'_> {
    // One value and nothing after it. Objects and arrays still open are kept in a list, not on the call stack, so deep
    // nesting cannot overflow it.
    fn is_document(&mut self) -> bool {
        let mut open_containers: Vec<u8> = Vec::new();
        loop {
            // A value.
            self.skip_whitespace();
            match self.peek() {
                Some(b'{') => {
                    self.pointer += 1;
                    self.skip_whitespace();
                    if self.peek() == Some(b'}') {
                        self.pointer += 1;
                    } else {
                        open_containers.push(b'{');
                        if !self.is_key_read() {
                            return false;
                        }
                        continue;
                    }
                }
                Some(b'[') => {
                    self.pointer += 1;
                    self.skip_whitespace();
                    if self.peek() == Some(b']') {
                        self.pointer += 1;
                    } else {
                        open_containers.push(b'[');
                        continue;
                    }
                }
                Some(b'"') => {
                    if !self.is_string_read() {
                        return false;
                    }
                }
                Some(b't') if self.is_word_read(b"true") => {}
                Some(b'f') if self.is_word_read(b"false") => {}
                Some(b'n') if self.is_word_read(b"null") => {}
                Some(b'-' | b'0'..=b'9') => {
                    if !self.is_number_read() {
                        return false;
                    }
                }
                _ => return false,
            }

            // What follows a value: a ',' and the next one, or the end of every object and array the value closes.
            loop {
                self.skip_whitespace();
                let Some(&open_container) = open_containers.last() else {
                    return self.pointer == self.bytes.len();
                };
                match (self.peek(), open_container) {
                    (Some(b','), b'{') => {
                        self.pointer += 1;
                        self.skip_whitespace();
                        if !self.is_key_read() {
                            return false;
                        }
                        break;
                    }
                    (Some(b','), _) => {
                        self.pointer += 1;
                        break;
                    }
                    (Some(b'}'), b'{') | (Some(b']'), b'[') => {
                        self.pointer += 1;
                        open_containers.pop();
                    }
                    _ => return false,
                }
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pointer).copied()
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pointer += 1;
        }
    }

    // A quoted key and the ':' after it.
    fn is_key_read(&mut self) -> bool {
        if self.peek() != Some(b'"') || !self.is_string_read() {
            return false;
        }
        self.skip_whitespace();
        if self.peek() != Some(b':') {
            return false;
        }
        self.pointer += 1;
        true
    }

    fn is_word_read(&mut self, word: &[u8]) -> bool {
        let is_word = self.bytes[self.pointer..].starts_with(word);
        if is_word {
            self.pointer += word.len();
        }
        is_word
    }

    // No control character, and a '\' only before one of the characters it can escape.
    fn is_string_read(&mut self) -> bool {
        self.pointer += 1;
        loop {
            let Some(byte) = self.peek() else {
                return false;
            };
            self.pointer += 1;
            match byte {
                b'"' => return true,
                b'\\' => {
                    let Some(escaped) = self.peek() else {
                        return false;
                    };
                    self.pointer += 1;
                    match escaped {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        b'u' => {
                            if !self.bytes.get(self.pointer..self.pointer + 4).is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit)) {
                                return false;
                            }
                            self.pointer += 4;
                        }
                        _ => return false,
                    }
                }
                0..=0x1F => return false,
                _ => {}
            }
        }
    }

    // An optional '-', a whole part with no leading zero, an optional fraction and an optional exponent.
    fn is_number_read(&mut self) -> bool {
        if self.peek() == Some(b'-') {
            self.pointer += 1;
        }
        match self.peek() {
            Some(b'0') => self.pointer += 1,
            Some(b'1'..=b'9') => self.skip_digits(),
            _ => return false,
        }
        if self.peek() == Some(b'.') {
            self.pointer += 1;
            if !self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                return false;
            }
            self.skip_digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pointer += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pointer += 1;
            }
            if !self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                return false;
            }
            self.skip_digits();
        }
        true
    }

    fn skip_digits(&mut self) {
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.pointer += 1;
        }
    }
}
