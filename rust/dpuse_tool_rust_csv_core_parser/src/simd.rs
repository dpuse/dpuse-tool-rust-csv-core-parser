//! The reader's second way of splitting records, with `simd-csv`, which looks for delimiters, quotes and line endings
//! many bytes at a time. `simd-csv` reads text it is handed whole, skips blank lines, takes a lone '\r' as text and
//! reads on past a quote in the middle of a value, where the reader must do as csv-parse does. So it is only handed
//! whole lines, and only the records it splits as `csv-core` would are taken from it: values with no quote or '\r' in
//! them, and quoted values whose only quotes inside are escaped pairs. `csv-core` reads everything else, as it does
//! when `simd-csv` is not used, so both ways give the same records, counts and issues.

use memchr::{memchr, memchr2, memrchr};
use simd_csv::{TotalReaderBuilder, ZeroCopyByteRecord};

use crate::{QUOTE, RecordReader};

// What the reader counted before a record's values were added, so they can be taken back out.
struct RecordStart {
    line_count: u32,
    previous_line_byte: u8,
}

impl RecordReader {
    /// Reads a chunk. `csv-core` first finishes the record the last chunk ended in, a line at a time. `simd-csv` then
    /// splits the lines that are whole, up to the chunk's last line ending. `csv-core` reads what is left: the start of
    /// a record the chunk ends in, or everything from the first record `simd-csv` could not be trusted with.
    pub(crate) fn read_with_simd(&mut self, input: &[u8]) {
        let mut offset = 0;
        while !self.is_at_record_start && offset < input.len() {
            let line_end = memchr(b'\n', &input[offset..]).map_or(input.len(), |index| offset + index + 1);
            self.read(&input[offset..line_end], false);
            offset = line_end;
        }
        if let Some(index) = memrchr(b'\n', &input[offset..]) {
            let lines_end = offset + index + 1;
            offset += self.read_whole_lines(&input[offset..lines_end]);
        }
        if offset < input.len() {
            self.read(&input[offset..], false);
        }
    }

    // Reads records from text that starts at the start of a record and ends with a line ending. Returns how many bytes
    // were read, which is fewer than were handed over when a record must be read by `csv-core`. Text that is not all
    // valid UTF-8 is left to `csv-core` whole, which puts a replacement character where a byte is not text.
    fn read_whole_lines(&mut self, input: &[u8]) -> usize {
        let Ok(text) = std::str::from_utf8(input) else {
            return 0;
        };
        let mut reader = TotalReaderBuilder::new().delimiter(self.delimiter).quote(QUOTE).has_headers(false).from_bytes(input);
        let mut read_count = 0;
        while let Some(record) = reader.read_zero_copy_byte_record() {
            // `simd-csv` steps over blank lines, and over a byte order mark at the start of its text. The bytes it
            // stepped over are those between the last record and this one, which is a slice of the same text.
            let record_bytes = record.as_slice();
            let record_start = record_bytes.as_ptr() as usize - input.as_ptr() as usize;
            read_count += self.skip_blank_lines(&input[read_count..record_start]);
            if read_count < record_start {
                return read_count;
            }
            // A record with no line ending after it ran to the end of the text inside a quote, so it is not whole.
            let record_end = record_start + record_bytes.len();
            let line_ending_length = match &input[record_end..] {
                [b'\n', ..] => 1,
                [b'\r', b'\n', ..] => 2,
                _ => return read_count,
            };
            if !self.push_record(&record, &text[record_start..record_end]) {
                return read_count;
            }
            read_count = record_end + line_ending_length;
        }
        read_count + self.skip_blank_lines(&input[read_count..])
    }

    // Adds a record's values to the batch and ends the record. Returns false, with nothing added, for a record
    // `csv-core` must read: one with a value `simd-csv` may have split differently, or with a problem to report.
    fn push_record(&mut self, record: &ZeroCopyByteRecord, record_text: &str) -> bool {
        let record_start = RecordStart { line_count: self.line_count, previous_line_byte: self.previous_line_byte };
        let holds_only_plain_values = memchr2(QUOTE, b'\r', record_text.as_bytes()).is_none();
        let mut value_start = 0;
        for value_bytes in record.iter() {
            let value = &record_text[value_start..value_start + value_bytes.len()];
            value_start += value_bytes.len() + 1;
            if !(holds_only_plain_values || self.is_value_readable(value)) {
                self.take_back_record(&record_start);
                return false;
            }
            self.push_readable_value(value);
        }
        self.line_count += 1;
        self.previous_line_byte = b'\n';
        self.previous_byte = b'\n';
        self.is_reader_stale = true;
        self.complete_record();
        true
    }

    // A value is read here when it is plain, with no quote or '\r' in it, or when quotes open and close it and every
    // quote between them is one of an escaped pair.
    fn is_value_readable(&self, value: &str) -> bool {
        let bytes = value.as_bytes();
        if bytes.first() != Some(&QUOTE) {
            return memchr2(QUOTE, b'\r', bytes).is_none();
        }
        if bytes.len() < 2 || bytes[bytes.len() - 1] != QUOTE {
            return false;
        }
        let mut quoted_bytes = &bytes[1..bytes.len() - 1];
        while let Some(quote_index) = memchr(QUOTE, quoted_bytes) {
            if quoted_bytes.get(quote_index + 1) != Some(&QUOTE) {
                return false;
            }
            quoted_bytes = &quoted_bytes[quote_index + 2..];
        }
        true
    }

    // Adds a value 'is_value_readable' passed. A quoted value is added without its quotes, with each escaped pair as
    // one quote, and the line endings inside it are counted.
    fn push_readable_value(&mut self, value: &str) {
        if !value.starts_with('"') {
            self.push_text(value);
            return;
        }
        if memchr2(b'\n', b'\r', value.as_bytes()).is_some() {
            self.count_lines(value.as_bytes()); // The opening quote comes first, so the byte before it does not matter.
        }
        self.is_field_quoted = true;
        let quoted_text = &value[1..value.len() - 1];
        if memchr(QUOTE, quoted_text.as_bytes()).is_none() {
            self.push_text(quoted_text);
            return;
        }
        let mut unescaped_value = core::mem::take(&mut self.unescaped_value);
        unescaped_value.clear();
        let mut rest = quoted_text;
        while let Some(quote_index) = memchr(QUOTE, rest.as_bytes()) {
            unescaped_value.push_str(&rest[..=quote_index]);
            rest = &rest[quote_index + 2..];
        }
        unescaped_value.push_str(rest);
        self.push_text(&unescaped_value);
        self.unescaped_value = unescaped_value; // Kept for its storage.
    }

    // Takes the values of the record being read back out of the batch, as if none of it had been read.
    fn take_back_record(&mut self, record_start: &RecordStart) {
        self.batch.text.truncate(self.complete_batch_text_byte_length);
        self.batch.value_ends.truncate(self.complete_batch_value_count);
        self.batch.value_quoted.truncate(self.complete_batch_value_count);
        self.record_value_count = 0;
        self.is_field_quoted = false;
        self.line_count = record_start.line_count;
        self.previous_line_byte = record_start.previous_line_byte;
    }
}
