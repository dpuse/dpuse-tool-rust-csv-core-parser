// ── DPUse Framework
import type { AuditStreamOptions, ColumnReadingConfig, ConvertedColumn, ConvertedRecordsChunk } from '@dpuse/dpuse-shared';
import { ConnectorError, constructTextDecoder, getValueDelimiterCharacter, parseDelimitedPreview } from '@dpuse/dpuse-shared'; // TODO: This should be  Module or Tool error?
import type { ConvertStreamOptions, ParseStreamOptions, ParseStreamSummary, SampleIssue, StoreValue, StreamAudit } from '@dpuse/dpuse-shared';
import type { ParsedRecord, ParsedRecordsChunk, ParsePreviewOptions, ParsePreviewResult, ParserInterface } from '@dpuse/dpuse-shared';
import type { StreamAuditResult, ToolConfig, ValueDelimiterId } from '@dpuse/dpuse-shared';

// ── Local Framework
import type * as RustModule from '../rust/dpuse_tool_rust_csv_core_parser/pkg/dpuse_tool_rust_csv_core_parser.js';

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

type RustBindings = typeof RustModule;

interface Utf8Transcoder {
    finish: () => Uint8Array;
    transcode: (bytes: Uint8Array) => Uint8Array;
}

// A record the Rust reader left out, as it hands it over.
interface RecordIssue {
    endLineNumber: number | undefined;
    fieldNumber: number;
    id: keyof typeof ISSUE_MESSAGES;
    lineNumber: number;
    value: string | undefined;
}

export interface CsvProcessingOptions {
    delimiter?: string;
    hasHeaders?: boolean;
}

export interface CsvProcessingSummary {
    processedRowCount: number;
    failedRowCount: number;
    durationMs?: number;
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

export const config = {
    id: 'rust-csv-core',
    name: 'Rust Core CSV',
    version: '0.1.0'
} as const;

const DEFAULT_CHUNK_SIZE = 10_000;

// The problems the Rust reader reports, under the codes csv-parse gives them.
const ISSUE_MESSAGES = {
    CSV_INVALID_CLOSING_QUOTE: 'A closing quote is followed by something other than a delimiter or the end of the record.',
    CSV_QUOTE_NOT_CLOSED: 'A quote opens and is never closed.',
    INVALID_OPENING_QUOTE: 'A quote opens in the middle of a value.'
} as const;

// How a column is read, as the Rust converter takes it: its type in the low three bits, then flags.
const COLUMN_KINDS = { boolean: 2, numeric: 3, string: 1, temporal: 4, unit: 5, unknown: 0 } as const;
const WHOLE_NUMBER_FLAG = 8;
const DECIMAL_SEPARATOR_FLAGS = { ',': 16, '.': 32 } as const;
const DATE_ORDER_FLAGS = { dayFirst: 64, monthFirst: 128 } as const;
const BLANK_VALUES_ARE_EMPTY_FLAG = 256;
const NULL_WORDS_ARE_EMPTY_FLAG = 512;

// What a state says of a record's value in a converted column.
const STATE_NULL = 0;
const STATE_VALUE = 1; // For a boolean, true.

// WebKit hands over a file stream in pieces of about 18 MB, against about 2 MB in Chromium. Each piece is copied into
// WebAssembly memory, which never shrinks, so pieces that large grew it to 567 MB. Each piece is read in slices of this
// size instead. A slice is a view, not a copy.
const MAX_SLICE_BYTE_COUNT = 1_048_576;

// ── State ────────────────────────────────────────────────────────────────────────────────────────────────────────────

const state: { rustBindingsPromise: Promise<RustBindings> | undefined } = {
    rustBindingsPromise: undefined
};

// ── Tools ────────────────────────────────────────────────────────────────────────────────────────────────────────────

/**
 * Parses CSV with a Rust core compiled to WebAssembly, in one of two modes: a transferable ReadableStream where the
 * browser supports one (Chromium), or chunk by chunk where it does not (Safari).
 */
export class Tool implements ParserInterface {
    private readonly toolConfigs;
    readonly config = config;

    constructor(toolConfigs: ToolConfig[]) {
        this.toolConfigs = toolConfigs;
    }

    /**
     * Parse stream. Reads delimited text from the stream. The caller owns the stream and its fetch, so a failed fetch is
     * the caller's to report. Aborting the signal stops the read and rejects with the signal's reason.
     */
    async *parseStream(stream: ReadableStream<Uint8Array>, options: ParseStreamOptions): AsyncGenerator<ParsedRecordsChunk, ParseStreamSummary, undefined> {
        const { RecordReader } = await loadRustBindings();
        const transcoder = await constructUtf8Transcoder(options.encodingId, this.toolConfigs);
        options.abortSignal.throwIfAborted();
        const recordReader = new RecordReader(convertDelimiterToByte(options.valueDelimiterId));
        const recordsPerChunk = Math.max(1, Math.floor(options.chunkSize ?? DEFAULT_CHUNK_SIZE));
        const reader = stream.getReader();
        // The stream may not be tied to the signal, so an abort cancels the read rather than waiting for the next chunk.
        const cancelRead = (): void => {
            void reader.cancel(options.abortSignal.reason).catch(ignoreCancelFailure);
        };
        options.abortSignal.addEventListener('abort', cancelRead, { once: true });

        let records: ParsedRecord[] = [];
        // Hands over each chunk as it fills. Nothing more is read until the receiver asks for the next one, so a slow
        // receiver holds the read back.
        function* takeFullChunks(batch: RustModule.RecordBatch): Generator<ParsedRecordsChunk> {
            for (const record of unpackRecordBatch(batch)) {
                records.push(record);
                if (records.length < recordsPerChunk) continue;
                const fullRecords = records;
                records = [];
                yield { records: fullRecords, typeId: 'parsingRecordArray' };
            }
        }

        try {
            let result = await reader.read();
            while (!result.done) {
                options.abortSignal.throwIfAborted();
                const bytes = transcoder == null ? result.value : transcoder.transcode(result.value);
                for (let sliceStart = 0; sliceStart < bytes.length; sliceStart += MAX_SLICE_BYTE_COUNT) {
                    yield* takeFullChunks(recordReader.pushChunk(bytes.subarray(sliceStart, sliceStart + MAX_SLICE_BYTE_COUNT)));
                }
                result = await reader.read();
            }
            options.abortSignal.throwIfAborted();
            if (transcoder != null) yield* takeFullChunks(recordReader.pushChunk(transcoder.finish()));
            yield* takeFullChunks(recordReader.finish(true));
            if (records.length > 0) yield { records, typeId: 'parsingRecordArray' };
            return {
                byteCount: recordReader.byteCount,
                commentLineCount: 0, // Comments are not read, as csv-parse is set up in 'dpuse-tool-adaltas-csv-parser'.
                emptyLineCount: recordReader.emptyLineCount,
                issueCount: recordReader.issueCount,
                issues: takeIssues(recordReader),
                lineCount: recordReader.lineCount,
                nonUniformRecordCount: recordReader.nonUniformRecordCount,
                recordCount: recordReader.recordCount,
                replacementCharacterCount: recordReader.replacementCharacterCount
            };
        } finally {
            options.abortSignal.removeEventListener('abort', cancelRead);
            recordReader.free();
            reader.releaseLock();
        }
    }

    /**
     * Parse preview. Reads the preview's bytes the same way as 'parseStream': UTF-8 goes straight to the reader, and any
     * other encoding is first read as UTF-8. A record with a malformed value is left out and reported as an issue. A
     * quote left open at the end of a preview cut short is a value the preview stopped in, not an issue.
     */
    async parsePreview(bytes: Uint8Array, options: ParsePreviewOptions): Promise<ParsePreviewResult> {
        const { RecordReader } = await loadRustBindings();
        const decoder = await constructTextDecoder(options.encodingId, this.toolConfigs);
        return await parseDelimitedPreview(bytes, options, decoder, async (preview, delimiter, isComplete): Promise<{ issues: SampleIssue[]; records: ParsedRecord[] }> => {
            const transcoder = await constructUtf8Transcoder(preview.encodingId, this.toolConfigs);
            const recordReader = new RecordReader(convertDelimiterToByte(delimiter));
            try {
                const records = unpackRecordBatch(recordReader.pushChunk(transcoder == null ? preview.bytes : transcoder.transcode(preview.bytes)));
                if (transcoder != null) {
                    const finalBatch = recordReader.pushChunk(transcoder.finish());
                    records.push(...unpackRecordBatch(finalBatch));
                }
                records.push(...unpackRecordBatch(recordReader.finish(isComplete)));
                return { issues: takeIssues(recordReader), records };
            } finally {
                recordReader.free();
            }
        });
    }

    /**
     * Audit stream. Reads delimited text as 'parseStream' does, but counts every value into its column's audit inside
     * WebAssembly, so no value crosses into JavaScript. Yields how many records each slice of the stream completed, and
     * reads no further until the next is asked for. Returns the audit for the caller to complete.
     */
    async *auditStream(stream: ReadableStream<Uint8Array>, options: AuditStreamOptions): AsyncGenerator<{ recordCount: number }, StreamAudit, undefined> {
        const { createRecordAuditor } = await loadRustBindings();
        const transcoder = await constructUtf8Transcoder(options.encodingId, this.toolConfigs);
        options.abortSignal.throwIfAborted();
        const recordAuditor = createRecordAuditor(convertDelimiterToByte(options.valueDelimiterId), options.hasHeaders !== false);
        let isHandedOver = false;
        try {
            for await (const slice of readSlices(stream, transcoder, options.abortSignal)) yield { recordCount: recordAuditor.pushChunk(slice) };
            const finalRecordCount = recordAuditor.finish(true);
            if (finalRecordCount > 0) yield { recordCount: finalRecordCount };
            const streamAudit: StreamAudit = {
                // Completing frees the auditor, so there is nothing left to discard.
                complete: ({ countsLeadingRecord, dateOrderId, decimalSeparatorId, declaredColumnConfigs = [], labels }) =>
                    // A column's declared type and subtype cross as text, empty where the source states none.
                    recordAuditor.complete(
                        countsLeadingRecord,
                        decimalSeparatorId === ',',
                        dateOrderId === 'dayFirst',
                        labels,
                        declaredColumnConfigs.map(({ dataTypeId }) => dataTypeId ?? ''),
                        declaredColumnConfigs.map(({ dataSubtypeId }) => dataSubtypeId ?? '')
                    ) as StreamAuditResult,
                discard: () => {
                    recordAuditor.free();
                },
                inferenceCounts: recordAuditor.inferenceCounts() as Record<string, number>[],
                leadingRecord: recordAuditor.leadingRecord() as ParsedRecord | undefined,
                summary: { ...buildSummary(recordAuditor), auditDuration: recordAuditor.auditDuration }
            };
            isHandedOver = true;
            return streamAudit;
        } finally {
            if (!isHandedOver) recordAuditor.free();
        }
    }

    /**
     * Convert stream. Reads delimited text as 'parseStream' does, and reads each value as its column's audited type
     * inside WebAssembly, as the engine's 'convertValue' and 'deriveValue' read it. Yields the records of each slice of
     * the stream a column at a time, so a load is handed typed arrays rather than text. The records are gathered until
     * there are 'chunkSize' of them, because a store pays for every chunk it is handed and a slice often holds few, so a
     * chunk holds at least that many, and the last holds the rest. The first chunk carries the header, even when it
     * holds no record, so a caller can check the header of an item that has nothing under it.
     */
    async *convertStream(stream: ReadableStream<Uint8Array>, options: ConvertStreamOptions): AsyncGenerator<ConvertedRecordsChunk, ParseStreamSummary, undefined> {
        const { createRecordConverter } = await loadRustBindings();
        const transcoder = await constructUtf8Transcoder(options.encodingId, this.toolConfigs);
        options.abortSignal.throwIfAborted();
        const { columnConfigs } = options;
        const recordsPerChunk = Math.max(1, Math.floor(options.chunkSize ?? DEFAULT_CHUNK_SIZE));
        const kinds = Uint16Array.from(columnConfigs, buildColumnKind);
        const sourceIndexes = Uint32Array.from(columnConfigs, (columnConfig, columnIndex) => columnConfig.derivedFromColumnIndex ?? columnIndex);
        const recordConverter = createRecordConverter(convertDelimiterToByte(options.valueDelimiterId), options.hasHeaders, kinds, sourceIndexes, recordsPerChunk);
        let isHeaderPending = options.hasHeaders;
        let unpackDuration = 0; // Taking the values out of WebAssembly is part of converting them, so it is timed with it.
        const takeChunk = (batch: RustModule.ConvertedBatch): ConvertedRecordsChunk => {
            const unpackStartedAt = performance.now();
            const chunk = unpackConvertedBatch(batch, columnConfigs, options.requiresArrowColumns === true);
            unpackDuration += performance.now() - unpackStartedAt;
            const headerRecord = isHeaderPending ? (recordConverter.leadingRecord() as (string | undefined)[] | undefined) : undefined;
            if (headerRecord == null) return chunk;
            isHeaderPending = false;
            return { ...chunk, headerRecord: headerRecord.map((value) => value ?? null) }; // A value with nothing written arrives undefined, and is null in a record.
        };
        try {
            for await (const slice of readSlices(stream, transcoder, options.abortSignal)) {
                const batch = recordConverter.pushChunk(slice);
                if (batch.recordCount > 0) yield takeChunk(batch);
                else batch.free(); // Too few records have been gathered yet.
            }
            const finalChunk = takeChunk(recordConverter.finish(true));
            if (finalChunk.recordCount > 0 || finalChunk.headerRecord != null) yield finalChunk;
            return { ...buildSummary(recordConverter), conversionDuration: recordConverter.conversionDuration + unpackDuration };
        } finally {
            recordConverter.free();
        }
    }

    /**
     * Process CSV data using transferable ReadableStream (Chromium path).
     */
    async processWithTransferableStream(
        stream: ReadableStream<Uint8Array>,
        options: CsvProcessingOptions = {},
        onProgress?: (rowCount: number) => void
    ): Promise<CsvProcessingSummary> {
        const xxxx = await loadRustBindings();
        const delimiter = options.delimiter?.codePointAt(0) ?? 44; // Default comma
        const hasHeaders = options.hasHeaders ?? true;

        const startTime = performance.now();
        let processedRowCount = 0;

        const progressCallback = (count: number): void => {
            processedRowCount += count;
            if (onProgress) onProgress(count);
        };

        try {
            await xxxx.stream_csv(stream, progressCallback, delimiter, hasHeaders);
            return {
                processedRowCount,
                failedRowCount: 0,
                durationMs: performance.now() - startTime
            };
        } catch (error) {
            throw new ConnectorError('Failed to process CSV stream.', 'dpuse-tool-rust-csv-core-parser|Tool|processWithTransferableStream', { cause: error });
        }
    }

    /**
     * Process CSV data using chunk-by-chunk approach (Safari fallback).
     */
    async processWithChunks(stream: ReadableStream<Uint8Array>, options: CsvProcessingOptions = {}, onProgress?: (rowCount: number) => void): Promise<CsvProcessingSummary> {
        const { CsvSession } = await loadRustBindings();
        const delimiter = options.delimiter?.codePointAt(0) ?? 44;
        const hasHeaders = options.hasHeaders ?? true;

        const startTime = performance.now();
        let processedRowCount = 0;
        const session = new CsvSession(delimiter, hasHeaders);

        try {
            const reader = stream.getReader();

            try {
                // eslint-disable-next-line @typescript-eslint/no-unnecessary-condition -- The loop ends when the reader reports 'done'.
                while (true) {
                    const { value, done } = await reader.read();
                    if (done) break;

                    // if (value) {
                    // eslint-disable-next-line @typescript-eslint/no-unsafe-assignment -- The WebAssembly bindings return untyped rows.
                    const rows = session.pushChunk(value);
                    const count = Array.isArray(rows) ? rows.length : 0;
                    processedRowCount += count;
                    if (onProgress && count > 0) onProgress(count);
                    // }
                }

                // Finish processing
                // eslint-disable-next-line @typescript-eslint/no-unsafe-assignment -- The WebAssembly bindings return untyped rows.
                const remainingRows = session.finish();
                const remainingCount = Array.isArray(remainingRows) ? remainingRows.length : 0;
                processedRowCount += remainingCount;
                if (onProgress && remainingCount > 0) onProgress(remainingCount);

                return {
                    processedRowCount,
                    failedRowCount: 0,
                    durationMs: performance.now() - startTime
                };
            } finally {
                reader.releaseLock();
            }
        } catch (error) {
            throw new ConnectorError('Failed to process CSV chunks.', 'dpuse-tool-rust-csv-core-parser|Tool|processWithChunks', { cause: error });
        }
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// The values of a converted column, one for each record, for a receiver that takes records value by value. A date, a
// time or both is a 'Date'. An Arrow column is for a store that takes it whole, so it is refused.
export function listConvertedValues(column: ConvertedColumn, recordCount: number): StoreValue[] {
    switch (column.typeId) {
        case 'arrow':
            throw new Error('An Arrow column has no values to list.');
        case 'boolean':
            return Array.from(column.states, (state) => (state === STATE_NULL ? null : state === STATE_VALUE));
        case 'numeric': {
            let bigIntIndex = 0;
            return Array.from(column.states, (state, index) => {
                if (state === STATE_NULL) return null;
                return state === STATE_VALUE ? (column.numbers[index] ?? null) : (column.bigInts[bigIntIndex++] ?? null);
            });
        }
        case 'temporal':
            return Array.from(column.states, (state, index) => (state === STATE_NULL ? null : new Date(column.milliseconds[index] ?? NaN)));
        case 'text':
            return column.values;
        case 'unknown':
            return Array.from({ length: recordCount }, () => null);
    }
}

// A stream that has already failed fails again when it is cancelled, and a stream can fail to cancel. Either way the
// read's own failure is the one reported, so this one is dropped, rather than left as an error nothing handles.
function ignoreCancelFailure(): void {
    // Nothing to do.
}

// The stream's bytes in slices the Rust reader can take, as UTF-8. The stream may not be tied to the signal, so an abort
// cancels the read rather than waiting for the next piece, and the read then rejects with the signal's reason.
async function* readSlices(stream: ReadableStream<Uint8Array>, transcoder: Utf8Transcoder | undefined, abortSignal: AbortSignal): AsyncGenerator<Uint8Array, void, undefined> {
    const reader = stream.getReader();
    const cancelRead = (): void => {
        void reader.cancel(abortSignal.reason).catch(ignoreCancelFailure);
    };
    abortSignal.addEventListener('abort', cancelRead, { once: true });
    try {
        let result = await reader.read();
        while (!result.done) {
            abortSignal.throwIfAborted();
            const bytes = transcoder == null ? result.value : transcoder.transcode(result.value);
            for (let sliceStart = 0; sliceStart < bytes.length; sliceStart += MAX_SLICE_BYTE_COUNT) yield bytes.subarray(sliceStart, sliceStart + MAX_SLICE_BYTE_COUNT);
            result = await reader.read();
        }
        abortSignal.throwIfAborted();
        if (transcoder != null) yield transcoder.finish();
    } finally {
        abortSignal.removeEventListener('abort', cancelRead);
        reader.releaseLock();
    }
}

// What a reader counted, once the read has ended.
function buildSummary(reader: RustModule.RecordAuditor | RustModule.RecordConverter): ParseStreamSummary {
    return {
        byteCount: reader.byteCount,
        commentLineCount: 0, // Comments are not read, as csv-parse is set up in 'dpuse-tool-adaltas-csv-parser'.
        emptyLineCount: reader.emptyLineCount,
        issueCount: reader.issueCount,
        issues: takeIssues(reader),
        lineCount: reader.lineCount,
        nonUniformRecordCount: reader.nonUniformRecordCount,
        recordCount: reader.recordCount,
        replacementCharacterCount: reader.replacementCharacterCount
    };
}

// A column worked out from another holds the units of its numbers. Any other is read as its audited type.
function buildColumnKind(columnConfig: ColumnReadingConfig): number {
    if (columnConfig.derivedFromColumnIndex != null) return COLUMN_KINDS.unit;
    const { blankValuesAreEmpty, dataSubtypeId, dataTypeId, dateOrderId, decimalSeparatorId, nullWordsAreEmpty } = columnConfig;
    let kind: number = COLUMN_KINDS[dataTypeId];
    if (dataSubtypeId === 'integer' || dataSubtypeId === 'bigint') kind |= WHOLE_NUMBER_FLAG;
    if (decimalSeparatorId != null) kind |= DECIMAL_SEPARATOR_FLAGS[decimalSeparatorId];
    if (dateOrderId != null) kind |= DATE_ORDER_FLAGS[dateOrderId];
    if (blankValuesAreEmpty === true) kind |= BLANK_VALUES_ARE_EMPTY_FLAG;
    if (nullWordsAreEmpty === true) kind |= NULL_WORDS_ARE_EMPTY_FLAG;
    return kind;
}

// Takes each column's parts out of the batch, which is freed once read. Only text is built value by value.
function unpackConvertedBatch(batch: RustModule.ConvertedBatch, columnConfigs: ColumnReadingConfig[], requiresArrowColumns: boolean): ConvertedRecordsChunk {
    const { recordCount } = batch;
    const invalidValueCounts = [...batch.invalidValueCounts()];
    const columns = columnConfigs.map((columnConfig, columnIndex): ConvertedColumn => {
        if (requiresArrowColumns) return unpackArrowColumn(batch, columnConfig, columnIndex);
        const typeId = columnConfig.derivedFromColumnIndex == null ? columnConfig.dataTypeId : 'string';
        switch (typeId) {
            case 'boolean':
                return { states: batch.takeStates(columnIndex), typeId };
            case 'numeric':
                return { bigInts: batch.takeBigInts(columnIndex), numbers: batch.takeNumbers(columnIndex), states: batch.takeStates(columnIndex), typeId };
            case 'temporal':
                return { milliseconds: batch.takeNumbers(columnIndex), states: batch.takeStates(columnIndex), typeId };
            case 'string': {
                const states = batch.takeStates(columnIndex);
                const textEnds = batch.takeTextEnds(columnIndex); // Taken before the text they are counted from.
                const text = batch.takeText(columnIndex);
                let valueStart = 0;
                const values = Array.from(states, (state, index) => {
                    const valueEnd = textEnds[index] ?? valueStart;
                    const value = state === STATE_NULL ? null : text.slice(valueStart, valueEnd);
                    valueStart = valueEnd;
                    return value;
                });
                return { typeId: 'text', values };
            }
            case 'unknown':
                return { typeId };
        }
    });
    batch.free();
    return { columns, invalidValueCounts, recordCount };
}

// A column as Apache Arrow keeps it, in the Arrow type a store gives a column of its type, so the store takes the
// blocks as they are and no value is read here. A column's values are taken before its nulls are counted, because a
// time that is not a moment has no value.
function unpackArrowColumn(batch: RustModule.ConvertedBatch, columnConfig: ColumnReadingConfig, columnIndex: number): ConvertedColumn {
    const { dataSubtypeId } = columnConfig;
    const typeId = columnConfig.derivedFromColumnIndex == null ? columnConfig.dataTypeId : 'string';
    const takePresence = (): { nullCount: number; typeId: 'arrow'; validity: Uint8Array } => {
        return { nullCount: batch.countArrowNulls(columnIndex), typeId: 'arrow', validity: batch.takeArrowValidity(columnIndex) };
    };
    switch (typeId) {
        case 'boolean': {
            const data = batch.takeArrowBooleans(columnIndex);
            return { ...takePresence(), arrowTypeId: 'bool', data };
        }
        case 'numeric': {
            if (dataSubtypeId === 'integer' || dataSubtypeId === 'bigint') {
                const data = batch.takeArrowWholeNumbers(columnIndex);
                return { ...takePresence(), arrowTypeId: 'int64', data };
            }
            const data = batch.takeArrowNumbers(columnIndex);
            return { ...takePresence(), arrowTypeId: 'float64', data };
        }
        case 'temporal': {
            if (dataSubtypeId === 'date' || dataSubtypeId === 'time') {
                const data = batch.takeArrowDays(columnIndex, dataSubtypeId === 'time');
                return { ...takePresence(), arrowTypeId: dataSubtypeId === 'time' ? 'timeMillisecond' : 'dateDay', data };
            }
            const data = batch.takeArrowTimestamps(columnIndex);
            return { ...takePresence(), arrowTypeId: 'timestampMillisecond', data };
        }
        case 'string': {
            const valueOffsets = batch.takeArrowTextOffsets(columnIndex); // Taken before the text they are worked out from.
            const data = batch.takeArrowTextBytes(columnIndex);
            return { ...takePresence(), arrowTypeId: 'utf-8', data, valueOffsets };
        }
        case 'unknown':
            return { typeId };
    }
}

// The Rust reader splits on one byte, so a delimiter the user typed must be one ASCII character. Anything longer is
// refused rather than cut to its first character, which would read the item wrongly.
function convertDelimiterToByte(delimiter: ValueDelimiterId): number {
    const character = getValueDelimiterCharacter(delimiter);
    const byte = character.codePointAt(0);
    if (byte == null || character.length !== 1 || byte > 0x7f) throw new Error(`Value delimiter '${character}' is not a single ASCII character.`);
    return byte;
}

// The Rust reader reads UTF-8. Text in any other encoding is decoded and encoded again as UTF-8 on the way in, so it is
// read as the shared decoder reads it. UTF-8 is passed straight through, which saves a copy of every chunk.
async function constructUtf8Transcoder(encodingId: string, toolConfigs: ToolConfig[]): Promise<Utf8Transcoder | undefined> {
    const decoder = await constructTextDecoder(encodingId, toolConfigs);
    if (decoder.encoding === 'utf-8') return undefined;
    const encoder = new TextEncoder();
    return {
        finish: () => encoder.encode(decoder.decode()),
        transcode: (bytes) => encoder.encode(decoder.decode(bytes, { stream: true }))
    };
}

// The issues the reader kept, each with the wording csv-parse gives the same problem, because the app shows its own
// text only for the ids it knows. A record left out is a warning, because the records after it are still read. A quote
// never closed is an error, because it takes in the rest of the text, so nothing after it is read.
function takeIssues(recordReader: RustModule.RecordAuditor | RustModule.RecordConverter | RustModule.RecordReader): SampleIssue[] {
    const recordIssues = recordReader.takeIssues() as RecordIssue[];
    return recordIssues.map(({ endLineNumber, fieldNumber, id, lineNumber, value }) => ({
        endLineNumber,
        fieldNumber,
        id,
        lineNumber,
        message: ISSUE_MESSAGES[id],
        severityId: id === 'CSV_QUOTE_NOT_CLOSED' ? 'error' : 'warning',
        value
    }));
}

// Builds each record in the batch, which is freed once read. A value with nothing written, such as ',,', is null, and
// an empty quoted value, '""', stays an empty string, so the two can still be told apart.
function unpackRecordBatch(batch: RustModule.RecordBatch): ParsedRecord[] {
    const recordValueCounts = batch.takeRecordValueCounts();
    const valueEnds = batch.takeValueEnds(); // Taken before the text they are counted from.
    const text = batch.takeText();
    const valueQuoted = batch.takeValueQuoted();
    batch.free();
    const records: ParsedRecord[] = [];
    let valueIndex = 0;
    let valueStart = 0;
    for (const valueCount of recordValueCounts) {
        const record: ParsedRecord = [];
        for (let index = 0; index < valueCount; index++) {
            const valueEnd = valueEnds[valueIndex] ?? valueStart;
            record.push(valueEnd === valueStart && valueQuoted[valueIndex] !== 1 ? null : text.slice(valueStart, valueEnd));
            valueStart = valueEnd;
            valueIndex++;
        }
        records.push(record);
    }
    return records;
}

// The WebAssembly loads once, on first use; the promise is kept so callers that arrive together share one load.
async function loadRustBindings(): Promise<RustBindings> {
    state.rustBindingsPromise ??= (async () => {
        const module = await import('../rust/dpuse_tool_rust_csv_core_parser/pkg/dpuse_tool_rust_csv_core_parser.js');
        await module.default();
        return module;
    })();
    return state.rustBindingsPromise;
}
