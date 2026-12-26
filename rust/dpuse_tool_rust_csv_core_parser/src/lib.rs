//! CSV streaming core for Data Positioning tool.
//!
//! This module wraps the `csv-core` parser so the browser can feed raw
//! bytes from a `ReadableStream` into WebAssembly and receive parsed rows.

use csv_core::{ReadFieldResult, ReadRecordResult, Reader, ReaderBuilder};
use dpuse_csv_parser_shared::{RecordAuditor, RecordBatch, RecordConverter, RecordCounts, RecordIssue, RecordSource, serialize_issues};
use futures::StreamExt;
use js_sys::{Function, Uint8Array};
use serde_wasm_bindgen::to_value;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::future_to_promise;
use wasm_streams::ReadableStream as WasmReadableStream;

#[wasm_bindgen]
pub fn init() {
    // Install better panic messages so JavaScript receives meaningful errors.
    console_error_panic_hook::set_once();
}

#[wasm_bindgen]
pub struct CsvSession {
    /// Incremental CSV reader from the `csv-core` crate.
    reader: Reader,
    /// Byte staging area that accumulates incoming data across pushes.
    buffer: Vec<u8>,
    /// Working storage for the current record produced by the parser.
    record_buffer: Vec<u8>,
    /// Offsets that mark the end of each field within `record_buffer`.
    field_ends: Vec<usize>,
    /// Bytes we have decoded for a record that is not yet complete.
    pending_record: Vec<u8>,
    /// Field boundaries that belong to the pending partial record.
    pending_field_ends: Vec<usize>,
    /// Whether the first row should be treated as headers.
    has_headers: bool,
    /// Flag that indicates we already skipped the header row.
    headers_skipped: bool,
    /// Cached normalized header names.
    normalized_headers: Option<Vec<String>>,
}

#[wasm_bindgen]
impl CsvSession {
    #[wasm_bindgen(constructor)]
    pub fn new(delimiter: u8, has_headers: bool) -> CsvSession {
        // Configure the CSV reader with the delimiter chosen by the caller.
        let reader = ReaderBuilder::new().delimiter(delimiter).build();

        CsvSession {
            reader,
            buffer: Vec::new(),
            record_buffer: vec![0; 1024],
            field_ends: vec![0; 32],
            pending_record: Vec::new(),
            pending_field_ends: Vec::new(),
            has_headers,
            headers_skipped: false,
            normalized_headers: None,
        }
    }

    #[wasm_bindgen(js_name = pushChunk)]
    pub fn push_chunk(&mut self, chunk: Uint8Array) -> Result<JsValue, JsValue> {
        // Copy the JavaScript `Uint8Array` into Rust-owned memory so the parser
        // can work with it after the JS engine moves on to the next chunk.
        let mut data = vec![0u8; chunk.length() as usize];
        chunk.copy_to(&mut data[..]);
        let records = self.push_bytes(&data)?;
        rows_to_js_value(records)
    }

    #[wasm_bindgen]
    pub fn finish(&mut self) -> Result<JsValue, JsValue> {
        // Flush all pending bytes and return any remaining rows.
        let records = self.finish_rows()?;
        rows_to_js_value(records)
    }

    fn push_bytes(&mut self, data: &[u8]) -> Result<Vec<Vec<String>>, JsValue> {
        // Append the new bytes and attempt to extract complete records.
        self.buffer.extend_from_slice(data);
        self.drain_records(false)
    }

    fn finish_rows(&mut self) -> Result<Vec<Vec<String>>, JsValue> {
        // Parse what is left, then tell the reader the input has ended so it returns a last row with no line ending.
        self.drain_records(true)
    }

    fn drain_records(&mut self, final_flush: bool) -> Result<Vec<Vec<String>>, JsValue> {
        // `output` collects the fully parsed rows for this call. We re-use the
        // `pending_*` vectors so partially read records survive across pushes.
        let mut output: Vec<Vec<String>> = Vec::new();
        let mut offset: usize = 0;
        let mut current_record = core::mem::take(&mut self.pending_record);
        let mut current_field_ends = core::mem::take(&mut self.pending_field_ends);

        loop {
            // An empty input tells `csv-core` the data has ended, so it is only passed on the final flush.
            let input = &self.buffer[offset..];
            if input.is_empty() && !final_flush {
                break;
            }
            let (result, in_read, out_written, ends_written) =
                self.reader
                    .read_record(input, &mut self.record_buffer, &mut self.field_ends);

            offset = offset.saturating_add(in_read);

            // Accumulate record bytes and field markers until we have a full row.
            if out_written > 0 {
                current_record.extend_from_slice(&self.record_buffer[..out_written]);
            }
            if ends_written > 0 {
                current_field_ends.extend_from_slice(&self.field_ends[..ends_written]);
            }

            match result {
                ReadRecordResult::Record => {
                    // We reached the end of a row. Materialise it as UTF-8 strings.
                    let row = build_row(&current_record, &current_field_ends)?;
                    if self.has_headers && !self.headers_skipped {
                        let normalized = row
                            .iter()
                            .map(|field| normalize_field_name(field))
                            .collect();
                        self.normalized_headers = Some(normalized);
                        // Discard the first row when headers are enabled.
                        self.headers_skipped = true;
                    } else {
                        let summary = summarize_row(&row);
                        if !summary.is_empty() {
                            output.push(row);
                        }
                    }
                    // Reset our scratch buffers for the next record.
                    current_record.clear();
                    current_field_ends.clear();
                }
                ReadRecordResult::InputEmpty => {
                    // On the final flush, go round again with empty input to complete any part-read last row.
                    if !final_flush {
                        break;
                    }
                }
                ReadRecordResult::OutputFull => {
                    // `csv-core` needs larger buffers; grow them exponentially
                    // to reduce reallocations on wide rows.
                    self.record_buffer
                        .resize(self.record_buffer.len().max(out_written + 1024) * 2, 0);
                }
                ReadRecordResult::OutputEndsFull => {
                    self.field_ends
                        .resize(self.field_ends.len().max(ends_written + 16) * 2, 0);
                }
                ReadRecordResult::End => break,
            }
        }

        if offset > 0 {
            // Discard consumed bytes so the buffer only holds unfinished data.
            self.buffer.drain(..offset);
        }

        if final_flush {
            // We are finishing the stream, so the buffer can be cleared.
            self.buffer.clear();
        }

        self.pending_record = current_record;
        self.pending_field_ends = current_field_ends;

        Ok(output)
    }
}

/// Where the reader is in the quotes of the value being read. `csv-core` reads any text without complaint, so the
/// quotes are followed here as well, to find the values csv-parse would refuse.
#[derive(Clone, Copy, PartialEq)]
enum QuoteState {
    Unquoted,  // No quote opened the value, so a quote inside it is a problem.
    Opening,   // The value's first byte, a quote, is next.
    Quoted,    // Inside the quotes.
    QuoteSeen, // A quote inside the quotes: the closing one, or the first of an escaped pair.
    Settled,   // The quotes closed, or a problem was reported, so nothing more is checked in this value.
}

/// Reads delimited text a chunk at a time and returns every record, the header included, as csv-parse does with the
/// options `dpuse-tool-adaltas-csv-parser` pins. `csv-core` skips blank lines and does not say whether a value was
/// quoted, so fields are read one at a time: a blank line becomes a record of one empty value, and a value is quoted
/// when its first character is the quote. A record with a malformed value is left out and reported as an issue, as
/// csv-parse does when told to skip records with errors, so one bad record does not spoil the read.
#[wasm_bindgen]
pub struct RecordReader {
    reader: Reader,
    delimiter: u8,
    field_output: Vec<u8>, // Working storage `csv-core` writes each part of a field into.
    field_bytes: Vec<u8>, // The field being read, which can span chunks.
    is_bom_checked: bool,
    leading_bytes: Vec<u8>, // The first bytes, held until there are enough to tell if they start with a byte order mark.
    is_at_record_start: bool,
    is_at_field_start: bool,
    is_field_quoted: bool,
    is_reader_stale: bool, // Values were read without `csv-core`, so it must start afresh before it reads the next.
    previous_byte: u8, // The last byte the fields were read from, so a '\n' straight after a '\r' ends the same line.
    previous_line_byte: u8, // The last byte lines were counted in.
    record_value_count: u32,
    first_record_value_count: Option<u32>,
    byte_count: f64,
    line_count: u32,
    non_uniform_record_count: u32,
    record_count: u32,
    batch: RecordBatch,
    complete_batch_text_byte_length: usize, // Where the last complete record ends in the batch. A batch holds only
    complete_batch_value_count: usize, // complete records, so the values of one still being read wait for the next.
    counted_batch_text_byte_length: usize, // How much of the batch's text has had its replacement characters counted.
    quote_state: QuoteState,
    record_start_line_count: u32, // `line_count` where the record being read started.
    is_record_bad: bool, // A value of the record being read is malformed, so the record is left out when it ends.
    is_record_cut: bool, // The read stopped part way through the record, so it is left out when it ends, but is not an issue.
    bad_record_count: u32,
    issues: Vec<RecordIssue>, // The first `MAX_KEPT_ISSUE_COUNT`. `bad_record_count` counts every one.
    replacement_character_count: u32,
}

const BYTE_ORDER_MARK: [u8; 3] = [0xEF, 0xBB, 0xBF];
const QUOTE: u8 = b'"';
const REPLACEMENT_CHARACTER: char = '\u{FFFD}';
const MAX_KEPT_ISSUE_COUNT: usize = 100; // As dpuse-shared's 'MAX_KEPT_ISSUE_COUNT'.
const MAX_ISSUE_VALUE_LENGTH: usize = 50; // As 'dpuse-tool-adaltas-csv-parser' cuts a value shown with an issue, so both parsers show the same.

#[wasm_bindgen]
impl RecordReader {
    #[wasm_bindgen(constructor)]
    pub fn new(delimiter: u8) -> RecordReader {
        RecordReader {
            reader: ReaderBuilder::new().delimiter(delimiter).quote(QUOTE).build(),
            delimiter,
            field_output: vec![0; 1024],
            field_bytes: Vec::new(),
            is_bom_checked: false,
            leading_bytes: Vec::new(),
            is_at_record_start: true,
            is_at_field_start: true,
            is_field_quoted: false,
            is_reader_stale: false,
            previous_byte: 0,
            previous_line_byte: 0,
            record_value_count: 0,
            first_record_value_count: None,
            byte_count: 0.0,
            line_count: 0,
            non_uniform_record_count: 0,
            record_count: 0,
            batch: RecordBatch { text: String::new(), value_ends: Vec::new(), value_quoted: Vec::new(), record_value_counts: Vec::new() },
            complete_batch_text_byte_length: 0,
            complete_batch_value_count: 0,
            counted_batch_text_byte_length: 0,
            quote_state: QuoteState::Unquoted,
            record_start_line_count: 0,
            is_record_bad: false,
            is_record_cut: false,
            bad_record_count: 0,
            issues: Vec::new(),
            replacement_character_count: 0,
        }
    }

    #[wasm_bindgen(js_name = pushChunk)]
    pub fn push_chunk(&mut self, chunk: &[u8]) -> RecordBatch {
        self.byte_count += chunk.len() as f64;
        if self.is_bom_checked {
            self.read(chunk, false);
        } else {
            self.leading_bytes.extend_from_slice(chunk);
            if self.leading_bytes.len() >= BYTE_ORDER_MARK.len() {
                self.read_leading_bytes();
            }
        }
        self.take_batch()
    }

    /// Ends the read. A quote still open is a problem only when the text is the whole item. A preview cut short stops
    /// part way through its last record, inside a quote or not, so that record was not read to its end and is left out
    /// without an issue. Otherwise a preview of the first 64 KB would count one record more than the same text read
    /// again, which ends at its last line ending.
    pub fn finish(&mut self, is_complete: bool) -> RecordBatch {
        if !self.is_bom_checked {
            self.read_leading_bytes();
        }
        if is_complete {
            if self.quote_state == QuoteState::Quoted {
                // The quote runs to the end of the text. A final line ending closes the last line rather than starting
                // another, so the quote ends on the line before it.
                let ends_with_line_ending = self.previous_line_byte == b'\n' || self.previous_line_byte == b'\r';
                self.report_issue_at("CSV_QUOTE_NOT_CLOSED", None, self.line_count - u32::from(ends_with_line_ending));
                self.is_record_bad = true;
            }
        } else if self.quote_state == QuoteState::Quoted || !self.is_at_record_start {
            self.is_record_cut = true;
        }
        self.read(&[], true);
        if self.previous_line_byte != 0 {
            self.line_count += 1; // The last line, even an empty one after a final line ending, as csv-parse counts it.
        }
        self.take_batch()
    }

    // csv-parse counts the empty line after a final line ending, and reads any other blank line as a record.
    #[wasm_bindgen(getter, js_name = emptyLineCount)]
    pub fn empty_line_count(&self) -> u32 {
        u32::from(self.previous_line_byte == b'\n' || self.previous_line_byte == b'\r')
    }

    #[wasm_bindgen(getter, js_name = byteCount)]
    pub fn byte_count(&self) -> f64 {
        self.byte_count
    }

    #[wasm_bindgen(getter, js_name = lineCount)]
    pub fn line_count(&self) -> u32 {
        self.line_count
    }

    #[wasm_bindgen(getter, js_name = nonUniformRecordCount)]
    pub fn non_uniform_record_count(&self) -> u32 {
        self.non_uniform_record_count
    }

    #[wasm_bindgen(getter, js_name = recordCount)]
    pub fn record_count(&self) -> u32 {
        self.record_count
    }

    /// Records left out because a value in them is malformed.
    #[wasm_bindgen(getter, js_name = issueCount)]
    pub fn issue_count(&self) -> u32 {
        self.bad_record_count
    }

    /// The characters decoding put in place of bytes that are not text, in the values read.
    #[wasm_bindgen(getter, js_name = replacementCharacterCount)]
    pub fn replacement_character_count(&self) -> u32 {
        self.replacement_character_count
    }

    /// The issues kept, moved out, so they can be taken only once.
    #[wasm_bindgen(js_name = takeIssues)]
    pub fn take_issues(&mut self) -> Result<JsValue, JsValue> {
        serialize_issues(core::mem::take(&mut self.issues))
    }
}

impl RecordReader {
    // A byte order mark is left out, as 'TextDecoder' leaves it out of the text csv-parse reads.
    fn read_leading_bytes(&mut self) {
        self.is_bom_checked = true;
        let leading_bytes = core::mem::take(&mut self.leading_bytes);
        let start = if leading_bytes.starts_with(&BYTE_ORDER_MARK) { BYTE_ORDER_MARK.len() } else { 0 };
        self.read(&leading_bytes[start..], false);
    }

    // Lines are counted as the bytes are read into values, not a chunk at a time, so `line_count` is the line the reader
    // is on when it finds a problem.
    fn read(&mut self, input: &[u8], is_final: bool) {
        let checked_text = CheckedText::new(input);
        let mut offset = 0;
        loop {
            if self.is_at_record_start {
                offset += self.skip_blank_lines(&input[offset..]);
            }
            if self.is_at_field_start && offset < input.len() {
                self.is_field_quoted = input[offset] == QUOTE;
                self.quote_state = if self.is_field_quoted { QuoteState::Opening } else { QuoteState::Unquoted };
                if self.is_at_record_start {
                    self.record_start_line_count = self.line_count;
                }
                self.is_at_field_start = false;
                self.is_at_record_start = false;
                let rest = &input[offset..];
                let checked_rest = checked_text.read_from(offset);
                if let Some(read_count) = if self.is_field_quoted { self.read_quoted_value(rest, checked_rest) } else { self.read_plain_value(rest, checked_rest) } {
                    offset += read_count;
                    continue;
                }
            }
            // An empty input tells `csv-core` the text has ended, so it is only passed at the end.
            let rest = &input[offset..];
            if rest.is_empty() && !is_final {
                break;
            }
            if self.is_reader_stale {
                // `csv-core` has not seen the values read without it, so it does not know a record is part read. At the
                // end of the text it would say nothing, where a delimiter with nothing after it ends the record with one
                // more value, which has nothing written.
                if rest.is_empty() && !self.is_at_record_start {
                    self.complete_value();
                    self.complete_record();
                    break;
                }
                self.reader.reset();
                self.is_reader_stale = false;
            }
            let (result, read_count, written_count) = self.reader.read_field(rest, &mut self.field_output);
            if read_count > 0 {
                self.previous_byte = rest[read_count - 1];
            }
            offset += read_count;
            let read_bytes = &rest[..read_count];
            // A value no quote opened is the usual case, so it is searched for a quote here, without a call.
            let needs_quote_check = match self.quote_state {
                QuoteState::Settled => false,
                QuoteState::Unquoted => read_bytes.iter().any(|&byte| byte == QUOTE),
                _ => true,
            };
            if needs_quote_check {
                self.check_quotes(read_bytes);
            }
            if self.is_field_quoted || read_count <= 2 {
                self.count_lines(read_bytes);
            } else {
                // A value no quote opened ends at its first line ending, so only its last two bytes can be one.
                self.previous_line_byte = read_bytes[read_count - 3];
                self.count_lines(&read_bytes[read_count - 2..]);
            }
            self.field_bytes.extend_from_slice(&self.field_output[..written_count]);
            match result {
                ReadFieldResult::InputEmpty => break,
                ReadFieldResult::OutputFull => {
                    let length = self.field_output.len();
                    self.field_output.resize(length * 2, 0);
                }
                ReadFieldResult::Field { record_end } => {
                    self.complete_value();
                    if record_end {
                        self.complete_record();
                    } else {
                        self.is_at_field_start = true;
                    }
                }
                ReadFieldResult::End => break,
            }
        }
    }

    // Reads a value no quote opened straight from the text, when all of it is there: it ends at the next delimiter or
    // line ending and holds no quote. This is nearly every value, and `csv-core` would copy it a byte at a time into its
    // own storage before it is copied again. Returns how many bytes were read, the delimiter or line ending included, or
    // None for a value `csv-core` must read: one that carries on into the next chunk, or one with a quote in it, which is
    // a problem to report. 'checked_input' is the same text where the chunk is known to be valid from here on, so the
    // value is not checked again.
    fn read_plain_value(&mut self, input: &[u8], checked_input: Option<&str>) -> Option<usize> {
        let delimiter = self.delimiter;
        let value_length = input.iter().position(|&byte| byte == delimiter || byte == b'\n' || byte == b'\r' || byte == QUOTE)?;
        let end_byte = input[value_length];
        if end_byte == QUOTE {
            return None;
        }
        if value_length > 0 {
            self.previous_line_byte = input[value_length - 1]; // The value holds no line ending, so only its end can be one.
        }
        self.count_lines(&input[value_length..=value_length]);
        self.previous_byte = end_byte;
        self.is_reader_stale = true;
        match checked_input.and_then(|text| text.get(..value_length)) {
            Some(value) => self.push_text(value),
            None => self.push_value(&input[..value_length]),
        }
        if end_byte == delimiter {
            self.is_at_field_start = true;
        } else {
            self.complete_record();
        }
        Some(value_length + 1)
    }

    // Reads a quoted value straight from the text, when all of it is there and it is the usual kind: no quote inside
    // the quotes, and a delimiter or line ending straight after them. Returns how many bytes were read, or None for a
    // value `csv-core` must read: one that carries on into the next chunk, one with an escaped quote, or one with text
    // after its closing quote, which is a problem to report. The text's last value, with nothing after its closing quote,
    // is also left to `csv-core`. 'checked_input' is the same text where the chunk is known to be valid from here on.
    fn read_quoted_value(&mut self, input: &[u8], checked_input: Option<&str>) -> Option<usize> {
        let closing_index = 1 + input[1..].iter().position(|&byte| byte == QUOTE)?;
        let end_index = closing_index + 1;
        let end_byte = *input.get(end_index)?;
        if end_byte != self.delimiter && end_byte != b'\n' && end_byte != b'\r' {
            return None;
        }
        let value_bytes = &input[1..closing_index];
        if value_bytes.iter().any(|&byte| byte == b'\n' || byte == b'\r') {
            self.count_lines(&input[..end_index]); // A line ending inside the quotes still counts.
        } else {
            self.previous_line_byte = QUOTE;
        }
        self.count_lines(&input[end_index..=end_index]);
        self.previous_byte = end_byte;
        self.is_reader_stale = true;
        match checked_input.and_then(|text| text.get(1..closing_index)) {
            Some(value) => self.push_text(value),
            None => self.push_value(value_bytes),
        }
        if end_byte == self.delimiter {
            self.is_at_field_start = true;
        } else {
            self.complete_record();
        }
        Some(end_index + 1)
    }

    // Lines are counted as csv-parse counts them: a '\r\n' is one line ending, and a line ending inside a quoted value
    // still counts.
    fn count_lines(&mut self, input: &[u8]) {
        for &byte in input {
            if byte == b'\r' || (byte == b'\n' && self.previous_line_byte != b'\r') {
                self.line_count += 1;
            }
            self.previous_line_byte = byte;
        }
    }

    // `csv-core` would skip a blank line, so they are taken before it sees them. A '\n' straight after a '\r' is the end
    // of the record just read, not a blank line.
    fn skip_blank_lines(&mut self, input: &[u8]) -> usize {
        let mut skipped_count = 0;
        for &byte in input {
            if byte != b'\n' && byte != b'\r' {
                break;
            }
            if !(byte == b'\n' && self.previous_byte == b'\r') {
                self.complete_value();
                self.complete_record();
            }
            self.previous_byte = byte;
            skipped_count += 1;
        }
        self.count_lines(&input[..skipped_count]);
        skipped_count
    }

    // Follows the quotes in the bytes just read into the value, which `csv-core` took as they came. A value's quotes are
    // malformed in three ways, each named as csv-parse names it: a quote inside a value that no quote opened, text
    // between a closing quote and the next delimiter, and a quote never closed, which `finish` finds. Only the quotes
    // are looked for, never every byte, so a well-formed value costs little.
    fn check_quotes(&mut self, bytes: &[u8]) {
        if self.quote_state == QuoteState::Unquoted {
            if let Some(quote_index) = bytes.iter().position(|&byte| byte == QUOTE) {
                let mut value_bytes = self.field_bytes.clone();
                value_bytes.extend_from_slice(&bytes[..quote_index]);
                self.report_issue("INVALID_OPENING_QUOTE", Some(&value_bytes), &bytes[..quote_index]);
                self.quote_state = QuoteState::Settled;
            }
            return;
        }
        let mut index = 0;
        while index < bytes.len() {
            match self.quote_state {
                QuoteState::Opening => {
                    self.quote_state = QuoteState::Quoted;
                    index += 1;
                }
                QuoteState::Quoted => match bytes[index..].iter().position(|&byte| byte == QUOTE) {
                    Some(quote_offset) => {
                        self.quote_state = QuoteState::QuoteSeen;
                        index += quote_offset + 1;
                    }
                    None => return,
                },
                QuoteState::QuoteSeen => {
                    let byte = bytes[index];
                    if byte == QUOTE {
                        self.quote_state = QuoteState::Quoted; // An escaped quote, so the value carries on.
                        index += 1;
                    } else {
                        if byte != self.delimiter && byte != b'\n' && byte != b'\r' {
                            self.report_issue("CSV_INVALID_CLOSING_QUOTE", Some(&[byte]), &bytes[..index]);
                        }
                        self.quote_state = QuoteState::Settled;
                        return;
                    }
                }
                _ => return,
            }
        }
    }

    // `bytes_before` are the bytes read since lines were last counted, up to the problem, so its line is exact.
    fn report_issue(&mut self, id: &'static str, value_bytes: Option<&[u8]>, bytes_before: &[u8]) {
        let mut problem_line_count = self.line_count;
        let mut previous_byte = self.previous_line_byte;
        for &byte in bytes_before {
            if byte == b'\r' || (byte == b'\n' && previous_byte != b'\r') {
                problem_line_count += 1;
            }
            previous_byte = byte;
        }
        self.report_issue_at(id, value_bytes, problem_line_count);
    }

    // Only a record's first problem is reported, so the count of issues is the count of records left out.
    // `problem_line_count` is the count of line endings before the problem, so the problem is on the line after them.
    fn report_issue_at(&mut self, id: &'static str, value_bytes: Option<&[u8]>, problem_line_count: u32) {
        if self.is_record_bad {
            return;
        }
        self.is_record_bad = true;
        if self.issues.len() >= MAX_KEPT_ISSUE_COUNT {
            return;
        }
        let line_number = self.record_start_line_count + 1;
        let problem_line_number = problem_line_count + 1;
        self.issues.push(RecordIssue {
            id,
            line_number,
            end_line_number: if problem_line_number > line_number { Some(problem_line_number) } else { None },
            field_number: self.record_value_count + 1,
            value: value_bytes.map(|bytes| {
                let text = String::from_utf8_lossy(bytes);
                if text.chars().count() <= MAX_ISSUE_VALUE_LENGTH { text.into_owned() } else { format!("{}…", text.chars().take(MAX_ISSUE_VALUE_LENGTH).collect::<String>()) }
            }),
        });
    }

    // Ends the value `csv-core` has read, which is held apart because it can span chunks.
    fn complete_value(&mut self) {
        let field_bytes = core::mem::take(&mut self.field_bytes);
        self.push_value(&field_bytes);
        self.field_bytes = field_bytes; // Kept for its storage.
        self.field_bytes.clear();
    }

    // A value whose bytes have not been checked. It is almost always valid UTF-8, which 'from_utf8' checks many bytes
    // at a time. 'from_utf8_lossy' checks a byte at a time, so it only converts a value that is not.
    fn push_value(&mut self, value_bytes: &[u8]) {
        match std::str::from_utf8(value_bytes) {
            Ok(value) => self.push_text(value),
            Err(_) => {
                let lossy_value = String::from_utf8_lossy(value_bytes).into_owned();
                self.push_text(&lossy_value);
            }
        }
    }

    fn push_text(&mut self, value: &str) {
        self.batch.text.push_str(value);
        self.batch.value_ends.push(self.batch.text.len() as u32);
        self.batch.value_quoted.push(u8::from(self.is_field_quoted));
        self.is_field_quoted = false;
        self.quote_state = QuoteState::Unquoted;
        self.record_value_count += 1;
    }

    // Replacement characters are counted in the text added to the batch since the last count, a run at a time rather
    // than a value at a time. Text is counted before any of it is taken back out, so a record left out still counts.
    fn count_replacement_characters(&mut self) {
        let uncounted_text = &self.batch.text[self.counted_batch_text_byte_length..];
        if !uncounted_text.is_ascii() {
            self.replacement_character_count += uncounted_text.matches(REPLACEMENT_CHARACTER).count() as u32;
        }
        self.counted_batch_text_byte_length = self.batch.text.len();
    }

    // Records are uneven when their number of values differs from the first record's, as csv-parse counts them.
    fn complete_record(&mut self) {
        // A record with a malformed value is left out: its values are taken back out of the batch, and it is counted as
        // an issue, not as a record. A record the read stopped part way through is left out the same way, uncounted.
        if self.is_record_bad || self.is_record_cut {
            if self.is_record_bad {
                self.bad_record_count += 1;
            }
            self.is_record_bad = false;
            self.is_record_cut = false;
            self.count_replacement_characters();
            self.batch.text.truncate(self.complete_batch_text_byte_length);
            self.batch.value_ends.truncate(self.complete_batch_value_count);
            self.batch.value_quoted.truncate(self.complete_batch_value_count);
            self.counted_batch_text_byte_length = self.complete_batch_text_byte_length;
            self.record_value_count = 0;
            self.is_at_record_start = true;
            self.is_at_field_start = true;
            return;
        }
        match self.first_record_value_count {
            None => self.first_record_value_count = Some(self.record_value_count),
            Some(count) if count != self.record_value_count => self.non_uniform_record_count += 1,
            Some(_) => {}
        }
        self.batch.record_value_counts.push(self.record_value_count);
        self.record_count += 1;
        self.record_value_count = 0;
        self.is_at_record_start = true;
        self.is_at_field_start = true;
        self.complete_batch_text_byte_length = self.batch.text.len();
        self.complete_batch_value_count = self.batch.value_ends.len();
    }

    // The next batch will hold about as much as this one, so its parts start with the room, not regrow to it.
    fn take_batch(&mut self) -> RecordBatch {
        self.count_replacement_characters();
        let complete_text_byte_length = self.complete_batch_text_byte_length as u32;
        let mut pending_text = self.batch.text.split_off(self.complete_batch_text_byte_length);
        let pending_value_ends = self.batch.value_ends.split_off(self.complete_batch_value_count);
        let mut pending_value_quoted = self.batch.value_quoted.split_off(self.complete_batch_value_count);
        pending_text.reserve(self.batch.text.len());
        pending_value_quoted.reserve(self.batch.value_quoted.len());
        let mut value_ends = Vec::with_capacity(pending_value_ends.len() + self.batch.value_ends.len());
        value_ends.extend(pending_value_ends.into_iter().map(|value_end| value_end - complete_text_byte_length));
        let record_value_counts = Vec::with_capacity(self.batch.record_value_counts.len());
        self.complete_batch_text_byte_length = 0;
        self.complete_batch_value_count = 0;
        self.counted_batch_text_byte_length = pending_text.len();
        core::mem::replace(&mut self.batch, RecordBatch { text: pending_text, value_ends, value_quoted: pending_value_quoted, record_value_counts })
    }
}

// The part of a chunk that is valid UTF-8, checked once for the whole chunk, many bytes at a time, so that a value read
// straight from the chunk is not checked again by itself.
struct CheckedText<'a> {
    start: usize, // Where the checked text starts in the chunk.
    text: &'a str,
}

impl<'a> CheckedText<'a> {
    // A chunk can start part way through a character the chunk before it ended in, so the rest of that character is
    // stepped over. The text ends at the first byte that is not valid, which is often a character the chunk ends in.
    fn new(input: &'a [u8]) -> CheckedText<'a> {
        let start = input.iter().take(3).take_while(|&&byte| byte & 0xC0 == 0x80).count();
        let bytes = &input[start..];
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or(""),
        };
        CheckedText { start, text }
    }

    // The chunk's text from 'offset' to the end of what is valid, or None where 'offset' is outside it.
    fn read_from(&self, offset: usize) -> Option<&'a str> {
        self.text.get(offset.checked_sub(self.start)?..)
    }
}

// The auditor and the converter read through this, so they are the same code in every parser.
impl RecordSource for RecordReader {
    fn push_chunk(&mut self, chunk: &[u8]) -> RecordBatch {
        RecordReader::push_chunk(self, chunk)
    }

    fn finish(&mut self, is_complete: bool) -> RecordBatch {
        RecordReader::finish(self, is_complete)
    }

    fn counts(&self) -> RecordCounts {
        RecordCounts {
            byte_count: self.byte_count,
            empty_line_count: self.empty_line_count(),
            issue_count: self.bad_record_count,
            line_count: self.line_count,
            non_uniform_record_count: self.non_uniform_record_count,
            record_count: self.record_count,
            replacement_character_count: self.replacement_character_count,
        }
    }

    fn take_issues(&mut self) -> Vec<RecordIssue> {
        core::mem::take(&mut self.issues)
    }
}

/// An auditor that reads with this parser's reader. 'holds_leading_record' keeps the first record out of the counts
/// until the auditor is told whether it is data.
#[wasm_bindgen(js_name = createRecordAuditor)]
pub fn create_record_auditor(delimiter: u8, holds_leading_record: bool) -> RecordAuditor {
    RecordAuditor::new(Box::new(RecordReader::new(delimiter)), holds_leading_record)
}

/// A converter that reads with this parser's reader. 'kinds' says how each column is read and 'source_indexes' which
/// value of a record it reads. 'skips_leading_record' leaves out a header, and records are gathered until there are
/// 'records_per_batch' of them.
#[wasm_bindgen(js_name = createRecordConverter)]
pub fn create_record_converter(delimiter: u8, skips_leading_record: bool, kinds: &[u16], source_indexes: &[u32], records_per_batch: u32) -> RecordConverter {
    RecordConverter::new(Box::new(RecordReader::new(delimiter)), skips_leading_record, kinds, source_indexes, records_per_batch)
}

/// Process a ReadableStream of CSV data with streaming support.
#[wasm_bindgen]
pub fn stream_csv(
    input: JsValue,
    progress_callback: Function,
    delimiter: u8,
    has_headers: bool,
) -> Result<js_sys::Promise, JsValue> {
    // `future_to_promise` bridges the async Rust future into a JS `Promise`
    // so callers in TypeScript can `await` the stream piping operation just
    // like any other asynchronous browser API.
    Ok(future_to_promise(async move {
        let mut session = CsvSession::new(delimiter, has_headers);
        let mut input_stream = WasmReadableStream::from_raw(input.into()).into_stream();
        let callback = progress_callback;

        while let Some(chunk) = input_stream.next().await {
            let chunk = chunk?;
            let view = Uint8Array::new(&chunk);
            let mut data = vec![0u8; view.length() as usize];
            view.copy_to(&mut data[..]);

            // Feed bytes into the session and report the processed row count.
            let rows = session.push_bytes(&data)?;
            if !rows.is_empty() {
                let count = JsValue::from_f64(rows.len() as f64);
                callback.call1(&JsValue::NULL, &count)?;
            }
        }

        // Flush tail bytes after the stream ends.
        let remaining = session.finish_rows()?;
        if !remaining.is_empty() {
            let count = JsValue::from_f64(remaining.len() as f64);
            callback.call1(&JsValue::NULL, &count)?;
        }

        Ok(JsValue::undefined())
    }))
}

/// Process chunks of CSV data iteratively (Safari fallback).
#[wasm_bindgen]
pub fn process_csv_chunks(
    delimiter: u8,
    has_headers: bool,
) -> CsvSession {
    CsvSession::new(delimiter, has_headers)
}

// Helper functions

fn build_row(record: &[u8], field_ends: &[usize]) -> Result<Vec<String>, JsValue> {
    let mut row = Vec::new();
    let mut start = 0;

    for &end in field_ends {
        let field_bytes = &record[start..end];
        let field_str = std::str::from_utf8(field_bytes)
            .map_err(|e| JsValue::from_str(&format!("UTF-8 error: {}", e)))?;
        row.push(field_str.to_string());
        start = end;
    }

    Ok(row)
}

fn normalize_field_name(field: &str) -> String {
    field
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' })
        .collect()
}

fn summarize_row(row: &[String]) -> String {
    // Check if row has any non-empty content
    row.iter().find(|s| !s.trim().is_empty()).map_or(String::new(), |_| "non-empty".to_string())
}

fn rows_to_js_value(rows: Vec<Vec<String>>) -> Result<JsValue, JsValue> {
    // Convert the Rust vectors into a JS array-of-arrays.
    to_value(&rows).map_err(|error| JsValue::from_str(&format!("Serialisation error: {error}")))
}
