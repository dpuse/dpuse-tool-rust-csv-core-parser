//! The currencies in `dpuse-resources/scripts/dimensions/data/finCurrencies.json`, as `currencyNames.ts` lists them. A
//! one letter symbol such as 'R' or 'L' is left out, because it reads as a code rather than as money.

use std::collections::HashSet;
use std::sync::OnceLock;

/// Single characters that are always money. Kept in this order, because the first that fits a value is taken.
pub(super) const CURRENCY_SYMBOLS: [&str; 30] = [
    "؋", "֏", "ƒ", "$", "₼", "৳", "¥", "₡", "£", "€", "₾", "₵", "₪", "₹", "﷼", "៛", "₩", "₸", "₭", "₮", "₨", "₦", "₱", "₲", "₽", "฿", "₺", "₴", "₫", "₣",
];

/// ISO 4217 codes, matched in capitals only, because 'top 10' and 'all 5' are words, not money.
pub(super) const CURRENCY_CODES: [&str; 162] = [
    "AED", "AFN", "ALL", "AMD", "ANG", "AOA", "ARS", "AUD", "AWG", "AZN", "BAM", "BBD", "BDT", "BGN", "BHD", "BIF", "BMD", "BND", "BOB", "BRL", "BSD", "BTN", "BWP", "BYN",
    "BZD", "CAD", "CDF", "CHF", "CKD", "CLP", "CNY", "COP", "CRC", "CUC", "CUP", "CVE", "CZK", "DJF", "DKK", "DOP", "DZD", "EGP", "ERN", "ETB", "EUR", "FJD", "FKP", "FOK",
    "GBP", "GEL", "GGP", "GHS", "GIP", "GMD", "GNF", "GTQ", "GYD", "HKD", "HNL", "HTG", "HUF", "IDR", "ILS", "IMP", "INR", "IQD", "IRR", "ISK", "JEP", "JMD", "JOD", "JPY",
    "KES", "KGS", "KHR", "KID", "KMF", "KPW", "KRW", "KWD", "KYD", "KZT", "LAK", "LBP", "LKR", "LRD", "LSL", "LYD", "MAD", "MDL", "MGA", "MKD", "MMK", "MNT", "MOP", "MRU",
    "MUR", "MVR", "MWK", "MXN", "MYR", "MZN", "NAD", "NGN", "NIO", "NOK", "NPR", "NZD", "OMR", "PAB", "PEN", "PGK", "PHP", "PKR", "PLN", "PYG", "QAR", "RON", "RSD", "RUB",
    "RWF", "SAR", "SBD", "SCR", "SDG", "SEK", "SGD", "SHP", "SLE", "SOS", "SRD", "SSP", "STN", "SYP", "SZL", "THB", "TJS", "TMT", "TND", "TOP", "TRY", "TTD", "TVD", "TWD",
    "TZS", "UAH", "UGX", "USD", "UYU", "UZS", "VES", "VND", "VUV", "WST", "XAF", "XCD", "XOF", "XPF", "YER", "ZAR", "ZMW", "ZWL",
];

/// Local abbreviations and dollar prefixes, matched exactly as written.
const CURRENCY_ABBREVIATIONS: [&str; 65] = [
    ".د.ب", ".ރ", "A$", "AU$", "Ar", "B/.", "Br", "Bs.", "Bs.S.", "C$", "CA$", "Db", "Esc", "FC", "Fr", "Fr.", "Ft", "HK$", "KM", "Ks", "Kz", "Kč", "Le", "MK", "MT", "MX$",
    "NT$", "NZ$", "Nfk", "Nu.", "R$", "RM", "Rp", "Rs", "Rs.", "S$", "S/", "Sh", "T$", "UM", "US$", "Vt", "ZK", "den", "kr", "lei", "so'm", "zł", "ЅМ", "дин.", "лв", "ج.س",
    "د.إ", "د.ا", "د.ت", "د.ج", "د.ك", "د.م.", "ر.س", "ر.ع.", "ر.ق", "ع.د", "ل.د", "ل.ل", "රු",
];

/// The longest name, in the length JavaScript gives it.
pub(super) const MAX_CURRENCY_NAME_LENGTH: usize = 5;

/// The name as the list holds it, when the text is a currency code or abbreviation.
pub(super) fn find_currency_name(text: &str) -> Option<&'static str> {
    static CURRENCY_NAMES: OnceLock<HashSet<&'static str>> = OnceLock::new();
    CURRENCY_NAMES.get_or_init(|| CURRENCY_CODES.iter().chain(CURRENCY_ABBREVIATIONS.iter()).copied().collect()).get(text).copied()
}

pub(super) fn is_currency_code(text: &str) -> bool {
    static CODES: OnceLock<HashSet<&'static str>> = OnceLock::new();
    CODES.get_or_init(|| CURRENCY_CODES.iter().copied().collect()).contains(text)
}
