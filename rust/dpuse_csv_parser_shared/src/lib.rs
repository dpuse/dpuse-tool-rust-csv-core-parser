//! What every DPUse delimited text parser shares, whichever reader splits the text into records: the batches records
//! cross into JavaScript in, the audit of each column and the conversion of each value to its column's type. A parser
//! adds only its reader, which implements `RecordSource`.

use serde_wasm_bindgen::to_value;
use wasm_bindgen::prelude::*;

pub mod inference;
mod records;

pub use records::{ConvertedBatch, RecordAuditor, RecordConverter};

/// A reader of delimited text, a chunk at a time. `RecordAuditor` and `RecordConverter` read through this, so they
/// work the same over any parser's reader.
pub trait RecordSource {
    /// Reads a chunk and gives the records it completed.
    fn push_chunk(&mut self, chunk: &[u8]) -> RecordBatch;

    /// Ends the read and gives the records that completed. 'is_complete' says the text was the whole item, not a
    /// preview cut short.
    fn finish(&mut self, is_complete: bool) -> RecordBatch;

    fn counts(&self) -> RecordCounts;

    /// The issues kept, moved out, so they can be taken only once.
    fn take_issues(&mut self) -> Vec<RecordIssue>;
}

/// What a reader has counted so far.
#[derive(Clone, Copy, Default)]
pub struct RecordCounts {
    pub byte_count: f64,
    pub empty_line_count: u32,
    pub issue_count: u32, // Records left out because a value in them is malformed.
    pub line_count: u32,
    pub non_uniform_record_count: u32,
    pub record_count: u32,
    pub replacement_character_count: u32, // The characters decoding put in place of bytes that are not text.
}

/// The records completed by one call of a reader, packed so that crossing into JavaScript costs a few copies rather
/// than one per value. The values are joined into `text`, and each ends at its entry in `value_ends`, counted in
/// bytes, as the audit and the conversion read them. The parts are public for a reader to fill, and are kept from
/// JavaScript, which takes them through the methods.
#[wasm_bindgen]
pub struct RecordBatch {
    #[wasm_bindgen(skip)]
    pub text: String,
    #[wasm_bindgen(skip)]
    pub value_ends: Vec<u32>,
    #[wasm_bindgen(skip)]
    pub value_quoted: Vec<u8>, // 1 where the value was quoted in the text.
    #[wasm_bindgen(skip)]
    pub record_value_counts: Vec<u32>,
}

/// Each part is moved out rather than read through a getter, because a getter must leave the field in place and so
/// clones it before JavaScript copies it. Each part can therefore be taken only once.
#[wasm_bindgen]
impl RecordBatch {
    #[wasm_bindgen(js_name = takeText)]
    pub fn take_text(&mut self) -> String {
        core::mem::take(&mut self.text)
    }

    /// Where each value ends, counted in UTF-16 code units so JavaScript can slice the values out directly. Taken
    /// before the text, which the ends are counted from.
    #[wasm_bindgen(js_name = takeValueEnds)]
    pub fn take_value_ends(&mut self) -> Vec<u32> {
        let value_ends = core::mem::take(&mut self.value_ends);
        list_utf16_ends(&self.text, value_ends)
    }

    #[wasm_bindgen(js_name = takeValueQuoted)]
    pub fn take_value_quoted(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.value_quoted)
    }

    #[wasm_bindgen(js_name = takeRecordValueCounts)]
    pub fn take_record_value_counts(&mut self) -> Vec<u32> {
        core::mem::take(&mut self.record_value_counts)
    }
}

/// A record a reader could not read, so it was left out. `id` is the code csv-parse gives the same problem, so the
/// app words it the same way whichever parser found it.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordIssue {
    pub id: &'static str,
    pub line_number: u32, // The record's first line, counting from 1.
    pub end_line_number: Option<u32>, // The line the problem is on, when it is past the record's first.
    pub field_number: u32, // The value's position in its record, counting from 1.
    pub value: Option<String>, // The value or character at fault, shortened when long.
}

/// Ends counted in bytes, as ends counted in UTF-16 code units, for JavaScript. In text that is all ASCII, which most
/// is, the two are the same. Otherwise the text is walked once to count them.
pub(crate) fn list_utf16_ends(text: &str, byte_ends: Vec<u32>) -> Vec<u32> {
    if text.is_ascii() {
        return byte_ends;
    }
    let mut utf16_ends = Vec::with_capacity(byte_ends.len());
    let mut characters = text.char_indices().peekable();
    let mut unit_count = 0;
    for byte_end in byte_ends {
        while let Some((_, character)) = characters.next_if(|(byte_index, _)| (*byte_index as u32) < byte_end) {
            unit_count += character.len_utf16() as u32;
        }
        utf16_ends.push(unit_count);
    }
    utf16_ends
}

/// The issues as JavaScript takes them, the same from every parser.
pub fn serialize_issues(issues: Vec<RecordIssue>) -> Result<JsValue, JsValue> {
    to_value(&issues).map_err(|error| JsValue::from_str(&error.to_string()))
}
