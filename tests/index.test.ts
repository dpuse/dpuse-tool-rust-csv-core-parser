// ── External Dependencies & Registrations
import { readFile } from 'node:fs/promises';
import { beforeAll, describe, expect, it, vi } from 'vitest';

// ── DPUse Framework
import type { AuditStreamOptions, ColumnReadingConfig, CompleteStreamAuditOptions, ConvertedRecordsChunk } from '@dpuse/dpuse-shared';
import { constructOtherValueDelimiterId, constructTextDecoder } from '@dpuse/dpuse-shared';
import type { ConvertStreamOptions, ParsedRecord, ParseStreamOptions, ParseStreamSummary, StoreValue } from '@dpuse/dpuse-shared';
import type { StreamAudit, ToolConfig } from '@dpuse/dpuse-shared';

// ── Local Framework
import type { ReaderId } from '@/index';
import { listConvertedValues, Tool } from '@/index';

// ── Mocks ────────────────────────────────────────────────────────────────────────────────────────────────────────────

// The shared decoder runs as it is, except for 'cp850'. The browser cannot read that encoding, so the shared decoder would
// load the decoder tool from the network. A stand-in decoder is returned instead, in which 0x82 is 'é'.
vi.mock('@dpuse/dpuse-shared', async (importOriginal) => {
    const original = await importOriginal<typeof import('@dpuse/dpuse-shared')>();
    const decode = (input?: Uint8Array): string => Array.from(input ?? [], (byte) => (byte === 0x82 ? 'é' : String.fromCodePoint(byte))).join('');
    const constructTextDecoder: typeof original.constructTextDecoder = (encodingId, toolConfigs) =>
        encodingId === 'cp850' ? Promise.resolve({ decode, encoding: 'cp850' }) : original.constructTextDecoder(encodingId, toolConfigs);
    return { ...original, constructTextDecoder: vi.fn(constructTextDecoder) };
});

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

const REPLACEMENT_CHARACTER = '\u{FFFD}';

// Only read by 'loadTool', which these tests never reach.
const TOOL_CONFIGS: ToolConfig[] = [
    {
        description: {},
        firstCreatedAt: null,
        icon: null,
        iconDark: null,
        id: 'dpuse-tool-iconv-lite-decoder',
        label: {},
        lastUpdatedAt: null,
        status: null,
        statusId: null,
        typeId: 'tool',
        vendorAccountURL: null,
        vendorDocumentationURL: null,
        vendorHomeURL: null,
        version: '1.0.0'
    }
];

// ── Tests ────────────────────────────────────────────────────────────────────────────────────────────────────────────

// The real Rust parser runs, built by 'npm run build' first. Its loader fetches the '.wasm' file beside it, which Node
// cannot do for a file URL, so fetch is stubbed to read it from disk.
const WASM_URL = new URL('../rust/dpuse_tool_rust_csv_core_parser/pkg/dpuse_tool_rust_csv_core_parser_bg.wasm', import.meta.url);

function createStream(...chunks: string[]): ReadableStream<Uint8Array> {
    const encoder = new TextEncoder();
    return new ReadableStream({
        start(controller): void {
            for (const chunk of chunks) controller.enqueue(encoder.encode(chunk));
            controller.close();
        }
    });
}

function listValues(chunks: ParsedRecord[][]): ParsedRecord[] {
    return chunks.flat();
}

function createByteStream(...chunks: Uint8Array[]): ReadableStream<Uint8Array> {
    return new ReadableStream({
        start(controller): void {
            for (const chunk of chunks) controller.enqueue(chunk);
            controller.close();
        }
    });
}

// A column with only what a test says about how it is read.
function buildColumn(overrides: Partial<ColumnReadingConfig> & Pick<ColumnReadingConfig, 'dataTypeId'>): ColumnReadingConfig {
    return { dataSubtypeId: undefined, dateOrderId: undefined, decimalSeparatorId: undefined, description: {}, id: 'column', label: {}, ...overrides } as ColumnReadingConfig;
}

// Each column's values, one for each record.
function listChunkValues({ columns, recordCount }: ConvertedRecordsChunk): StoreValue[][] {
    return columns.map((column) => listConvertedValues(column, recordCount));
}

// Columns of values turned into records of values.
function transpose(columns: StoreValue[][]): StoreValue[][] {
    return (columns[0] ?? []).map((_, recordIndex) => columns.map((column) => column[recordIndex] ?? null));
}

// Every test runs with each of the Rust core's readers, which must give the same records, counts and issues.
describe.each<ReaderId>(['csvCore', 'simdCsv'])('Tool reading with %s', (readerId) => {
    beforeAll(async () => {
        const wasmBytes = await readFile(WASM_URL);
        vi.stubGlobal(
            'fetch',
            vi.fn(() => Promise.resolve(new Response(wasmBytes, { headers: { 'Content-Type': 'application/wasm' } })))
        );
    });

    it('describes itself', () => {
        expect(new Tool(TOOL_CONFIGS, readerId).config).toEqual({ id: 'rust-csv-core', name: 'Rust Core CSV', version: '0.1.0' });
    });

    describe('parseStream', () => {
        const parseStreamOptions = { abortSignal: new AbortController().signal, chunkSize: undefined, dataFormatId: 'dtv', encodingId: 'utf-8', valueDelimiterId: ',' } as const;

        async function parseStream(
            stream: ReadableStream<Uint8Array>,
            options: Partial<ParseStreamOptions> = {}
        ): Promise<{ chunks: ParsedRecord[][]; summary: ParseStreamSummary }> {
            const chunks: ParsedRecord[][] = [];
            const parsing = new Tool(TOOL_CONFIGS, readerId).parseStream(stream, { ...parseStreamOptions, ...options });
            let result = await parsing.next();
            while (result.done !== true) {
                chunks.push(result.value.records);
                result = await parsing.next();
            }
            return { chunks, summary: result.value };
        }

        it('returns every record, the header included, with null for nothing written and an empty string for ""', async () => {
            const { chunks, summary } = await parseStream(createStream('"a",b\n', ',""\n'));

            expect(chunks.flat()).toEqual([
                ['a', 'b'],
                [null, '']
            ]);
            expect(summary).toEqual({
                byteCount: 10,
                commentLineCount: 0,
                emptyLineCount: 1,
                issueCount: 0,
                issues: [],
                lineCount: 3,
                nonUniformRecordCount: 0,
                recordCount: 2,
                replacementCharacterCount: 0
            });
        });

        it('reads values split across chunks, with line endings and delimiters inside quotes', async () => {
            const { chunks, summary } = await parseStream(createStream('a,"x', '\ny, ', 'z"\r', '\n1,2'));

            expect(listValues(chunks)).toEqual([
                ['a', 'x\ny, z'],
                ['1', '2']
            ]);
            expect(summary.lineCount).toBe(3);
            expect(summary.emptyLineCount).toBe(0);
        });

        it('reads the same records whether a value is whole in a chunk or split, quoted or not', async () => {
            const text = 'a,"b",\r\n"c\nd",,"e""f"\n1,"2"\r"3",4,';
            const whole = await parseStream(createStream(text));
            const split = await parseStream(createStream(...text.split(''))); // A character to a chunk.

            expect(listValues(whole.chunks)).toEqual([
                ['a', 'b', null],
                ['c\nd', null, 'e"f'],
                ['1', '2'],
                ['3', '4', null] // A delimiter that ends the text has one more value after it, with nothing written.
            ]);
            expect(listValues(split.chunks)).toEqual(listValues(whole.chunks));
            expect(split.summary).toEqual(whole.summary);
            expect(whole.summary).toMatchObject({ issueCount: 0, lineCount: 5, nonUniformRecordCount: 1, recordCount: 4 });
        });

        it('reads a blank line as a record of one value with nothing written, and counts uneven records, as csv-parse does', async () => {
            const { chunks, summary } = await parseStream(createStream('a,b\n\n1\n1,2,3\n'));

            expect(listValues(chunks)).toEqual([['a', 'b'], [null], ['1'], ['1', '2', '3']]);
            expect(summary.nonUniformRecordCount).toBe(3);
            expect(summary.recordCount).toBe(4);
        });

        it('leaves out a byte order mark, even split across chunks', async () => {
            const bytes = new Uint8Array([0xef, 0xbb, 0xbf, ...new TextEncoder().encode('a,b\n')]);
            const stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(bytes.subarray(0, 2));
                    controller.enqueue(bytes.subarray(2));
                    controller.close();
                }
            });

            const { chunks } = await parseStream(stream);

            expect(listValues(chunks)).toEqual([['a', 'b']]);
        });

        it('reads text that is not UTF-8, and characters outside ASCII', async () => {
            const stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new Uint8Array([0x63, 0x61, 0x66, 0xe9, 0x3b, 0x31, 0x0a])); // 'café;1' in Windows-1252.
                    controller.close();
                }
            });

            const { chunks: latinChunks } = await parseStream(stream, { encodingId: 'windows-1252', valueDelimiterId: ';' });
            const { chunks: utf8Chunks } = await parseStream(createStream('😀,é\n'));

            expect(listValues(latinChunks)).toEqual([['café', '1']]);
            expect(listValues(utf8Chunks)).toEqual([['😀', 'é']]);
        });

        it('reads text in an encoding the browser cannot read through the shared decoder, handing it the tool configs', async () => {
            const stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new Uint8Array([0x63, 0x61, 0x66, 0x82, 0x3b, 0x31, 0x0a])); // 'café;1' in cp850.
                    controller.close();
                }
            });

            const { chunks } = await parseStream(stream, { encodingId: 'cp850', valueDelimiterId: ';' });

            expect(constructTextDecoder).toHaveBeenLastCalledWith('cp850', TOOL_CONFIGS);
            expect(listValues(chunks)).toEqual([['café', '1']]);
        });

        it('reads a piece larger than a slice, with a character split between slices', async () => {
            const value = 'é'.repeat(300_000); // 600,000 bytes, so a slice of 1,048,576 bytes ends inside the second record's 'é'.

            const { chunks } = await parseStream(createStream(`${value}\n${value}\n${value}\n`));

            expect(listValues(chunks)).toEqual([[value], [value], [value]]);
        });

        it('leaves out a record with a quote in the middle of a value, and reports it with its line, value and record', async () => {
            const { chunks, summary } = await parseStream(createStream('a,b\n1,5" screen\n2,ok\n'));

            expect(listValues(chunks)).toEqual([
                ['a', 'b'],
                ['2', 'ok']
            ]);
            expect(summary).toMatchObject({ issueCount: 1, lineCount: 4, nonUniformRecordCount: 0, recordCount: 2 });
            expect(summary.issues).toEqual([
                {
                    endLineNumber: undefined,
                    fieldNumber: 2,
                    id: 'INVALID_OPENING_QUOTE',
                    lineNumber: 2,
                    message: 'A quote opens in the middle of a value.',
                    severityId: 'warning',
                    value: '5'
                }
            ]);
        });

        it('leaves out a record with text after a closing quote, on the line the problem is on, even split across chunks', async () => {
            const { chunks, summary } = await parseStream(createStream('a,b\n1,"x\ny', '"z,3\n2,ok\n'));

            expect(listValues(chunks)).toEqual([
                ['a', 'b'],
                ['2', 'ok']
            ]);
            expect(summary.issues).toEqual([expect.objectContaining({ endLineNumber: 3, fieldNumber: 2, id: 'CSV_INVALID_CLOSING_QUOTE', lineNumber: 2, value: 'z' })]);
        });

        it('reports a quote that is never closed, from the line it opens on to the end, and leaves its record out', async () => {
            const { chunks, summary } = await parseStream(createStream('a,b\n1,"x\n2,ok\n'));

            expect(listValues(chunks)).toEqual([['a', 'b']]);
            expect(summary.issues).toEqual([expect.objectContaining({ endLineNumber: 3, id: 'CSV_QUOTE_NOT_CLOSED', lineNumber: 2, severityId: 'error' })]); // Nothing after it is read, so it is an error.
            expect(summary.recordCount).toBe(1);
        });

        it('ends a quote that is never closed on the last line of text, whether or not a line ending follows it', async () => {
            const { summary } = await parseStream(createStream('a,b\n1,"x\n2,ok'));

            expect(summary.issues).toEqual([expect.objectContaining({ endLineNumber: 3, id: 'CSV_QUOTE_NOT_CLOSED', lineNumber: 2 })]);
        });

        it('accepts escaped quotes, quoted delimiters and a closing quote at the end of the text', async () => {
            const { chunks, summary } = await parseStream(createStream('"a ""b""","c,d"\n"e","f"'));

            expect(listValues(chunks)).toEqual([
                ['a "b"', 'c,d'],
                ['e', 'f']
            ]);
            expect(summary.issueCount).toBe(0);
        });

        it('reports only the first problem in a record, counts every record left out and keeps the first 100 issues', async () => {
            const badRecords = Array.from({ length: 130 }, (_value, index) => `${String(index)},a"b,c"d\n`).join('');

            const { chunks, summary } = await parseStream(createStream(`x,y,z\n${badRecords}1,2,3\n`));

            expect(listValues(chunks)).toEqual([
                ['x', 'y', 'z'],
                ['1', '2', '3']
            ]);
            expect(summary.issueCount).toBe(130);
            expect(summary.issues).toHaveLength(100);
            expect(summary.issues.at(-1)).toMatchObject({ lineNumber: 101 });
        });

        it('counts the characters put in place of bytes that are not text, in UTF-8 and in another encoding', async () => {
            const invalidUtf8Stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new Uint8Array([0x63, 0x61, 0x66, 0xe9, 0x2c, 0xe9, 0x0a])); // 'café,é' in Windows-1252, read as UTF-8.
                    controller.close();
                }
            });
            const oddByteStream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new Uint8Array([0x61, 0x00, 0x0a, 0x00, 0x62])); // 'a' and a line feed in UTF-16LE, then half a character.
                    controller.close();
                }
            });

            const { chunks, summary } = await parseStream(invalidUtf8Stream);
            const { summary: transcodedSummary } = await parseStream(oddByteStream, { encodingId: 'utf-16le' });
            const { summary: cleanSummary } = await parseStream(createStream('café,é\n'));

            expect(listValues(chunks)).toEqual([[`caf${REPLACEMENT_CHARACTER}`, REPLACEMENT_CHARACTER]]);
            expect(summary.replacementCharacterCount).toBe(2);
            expect(transcodedSummary.replacementCharacterCount).toBe(1);
            expect(cleanSummary.replacementCharacterCount).toBe(0);
        });

        it('reads short values around a character split between chunks, and the values after a byte that is not text', async () => {
            const splitBytes = new TextEncoder().encode('é,ü\nñ,ö\n');
            const splitStream = createByteStream(splitBytes.subarray(0, 7), splitBytes.subarray(7)); // The first chunk ends inside 'ñ'.
            const invalidStream = createByteStream(new Uint8Array([0x61, 0x2c, 0xe9, 0x0a, 0xc3, 0xa9, 0x2c, 0x62, 0x0a])); // 'a', a byte that is not text, then 'é,b'.

            const { chunks: splitChunks, summary: splitSummary } = await parseStream(splitStream);
            const { chunks: invalidChunks, summary: invalidSummary } = await parseStream(invalidStream);

            expect(listValues(splitChunks)).toEqual([
                ['é', 'ü'],
                ['ñ', 'ö']
            ]);
            expect(splitSummary.replacementCharacterCount).toBe(0);
            expect(listValues(invalidChunks)).toEqual([
                ['a', REPLACEMENT_CHARACTER],
                ['é', 'b']
            ]);
            expect(invalidSummary.replacementCharacterCount).toBe(1);
        });

        it('hands records over in chunks of the size asked for', async () => {
            const { chunks } = await parseStream(createStream('1\n2\n3\n4\n5\n'), { chunkSize: 2 });

            expect(chunks.map((records) => records.length)).toEqual([2, 2, 1]);
        });

        it('reads no further until the next chunk is asked for, and releases the stream when the receiver stops', async () => {
            const pull = vi.fn((controller: ReadableStreamDefaultController<Uint8Array>) => {
                controller.enqueue(new TextEncoder().encode('1\n2\n'));
            });
            const stream = new ReadableStream<Uint8Array>({ pull }, { highWaterMark: 0 });
            const parsing = new Tool(TOOL_CONFIGS, readerId).parseStream(stream, { ...parseStreamOptions, chunkSize: 2 });

            await parsing.next();
            const pullCount = pull.mock.calls.length;
            await new Promise((resolve) => setTimeout(resolve, 10));
            expect(pull).toHaveBeenCalledTimes(pullCount);

            await parsing.return({} as ParseStreamSummary);
            expect(stream.locked).toBe(false);
        });

        it('rejects with the reason when aborted', async () => {
            const abortController = new AbortController();
            const stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new TextEncoder().encode('a\n'));
                }
            });
            setTimeout(() => {
                abortController.abort(new Error('Stopped.'));
            }, 0);

            await expect(parseStream(stream, { abortSignal: abortController.signal })).rejects.toThrow('Stopped.');
        });

        it('leaves no error unhandled when the read is stopped and the stream fails to cancel', async () => {
            const abortController = new AbortController();
            const stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new TextEncoder().encode('a\n'));
                },
                cancel(): void {
                    throw new Error('Cancel failed.');
                }
            });
            setTimeout(() => {
                abortController.abort(new Error('Stopped.'));
            }, 0);

            await expect(parseStream(stream, { abortSignal: abortController.signal })).rejects.toThrow('Stopped.');
        });

        it('reads with a value delimiter the user typed', async () => {
            const { chunks } = await parseStream(createStream('a#b\n1#2\n'), { valueDelimiterId: constructOtherValueDelimiterId('#') });

            expect(chunks.flat()).toEqual([
                ['a', 'b'],
                ['1', '2']
            ]);
        });

        // The reader splits on one byte, so a longer delimiter would otherwise be cut to its first character.
        it.each(['||', 'é'])("refuses the typed value delimiter '%s', which is not one ASCII character", async (text) => {
            const parsing = parseStream(createStream('a||b\n'), { valueDelimiterId: constructOtherValueDelimiterId(text) });

            await expect(parsing).rejects.toThrow(`Value delimiter '${text}' is not a single ASCII character.`);
        });
    });

    describe('parsePreview', () => {
        it('finds the delimiter and reads every record, with no issues', async () => {
            const bytes = new TextEncoder().encode('a;b\n1;"2"\n');
            const result = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { dataFormatId: 'dtv', encodingId: 'utf-8', isComplete: true, valueDelimiterIds: [',', ';'] });

            expect(result.valueDelimiterId).toBe(';');
            expect(result.recordDelimiterId).toBe('\n');
            expect(result.issues).toEqual([]);
            expect(result.parsedRecords[1]).toEqual(['1', '2']);
        });

        it('reports a malformed record in a preview and leaves it out, as parseStream does', async () => {
            const bytes = new TextEncoder().encode('a,b\n1,"x"y\n2,ok\n');
            const result = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { dataFormatId: 'dtv', encodingId: 'utf-8', isComplete: true, valueDelimiterIds: [','] });

            expect(result.parsedRecords).toEqual([
                ['a', 'b'],
                ['2', 'ok']
            ]);
            expect(result.issues).toEqual([expect.objectContaining({ id: 'CSV_INVALID_CLOSING_QUOTE', lineNumber: 2, value: 'y' })]);
        });

        it('takes a quote left open at the end of a preview cut short as a value it stopped in, not an issue', async () => {
            const bytes = new TextEncoder().encode('a,b\n1,"x\n2');
            const options = { dataFormatId: 'dtv' as const, encodingId: 'utf-8', valueDelimiterIds: [',' as const] };
            const cutShort = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { ...options, isComplete: false });
            const whole = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { ...options, isComplete: true });

            expect(cutShort.parsedRecords).toEqual([['a', 'b']]);
            expect(cutShort.issues).toEqual([]);
            expect(whole.issues).toEqual([expect.objectContaining({ id: 'CSV_QUOTE_NOT_CLOSED', lineNumber: 2 })]);
        });

        it('leaves out the record a preview cut short stops part way through, without an issue', async () => {
            const bytes = new TextEncoder().encode('1,a\n2,b\n3,c');
            const options = { dataFormatId: 'dtv' as const, encodingId: 'utf-8', valueDelimiterIds: [',' as const] };
            const cutShort = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { ...options, isComplete: false });
            const whole = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { ...options, isComplete: true });

            expect(cutShort.parsedRecords).toEqual([
                ['1', 'a'],
                ['2', 'b']
            ]);
            expect(cutShort.issues).toEqual([]);
            expect(whole.parsedRecords).toEqual([
                ['1', 'a'],
                ['2', 'b'],
                ['3', 'c']
            ]);
        });

        it('keeps every record of a preview cut short at a line ending', async () => {
            const bytes = new TextEncoder().encode('1,a\n2,b\n');
            const result = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { dataFormatId: 'dtv', encodingId: 'utf-8', isComplete: false, valueDelimiterIds: [','] });

            expect(result.parsedRecords).toEqual([
                ['1', 'a'],
                ['2', 'b']
            ]);
        });

        it('reads a preview in another encoding as UTF-8, as parseStream does', async () => {
            const bytes = new Uint8Array([0x63, 0x61, 0x66, 0xe9, 0x3b, 0x31, 0x0a]); // 'café;1' in windows-1252.
            const result = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { dataFormatId: 'dtv', encodingId: 'windows-1252', isComplete: true, valueDelimiterIds: [';'] });

            expect(result.parsedRecords).toEqual([['café', '1']]);
        });

        it('reads a preview in an encoding the browser cannot read through the shared decoder, as parseStream does', async () => {
            const bytes = new Uint8Array([0x63, 0x61, 0x66, 0x82, 0x3b, 0x31, 0x0a]); // 'café;1' in cp850.
            const result = await new Tool(TOOL_CONFIGS, readerId).parsePreview(bytes, { dataFormatId: 'dtv', encodingId: 'cp850', isComplete: true, valueDelimiterIds: [';'] });

            expect(result.parsedRecords).toEqual([['café', '1']]);
        });
    });

    describe('auditStream', () => {
        const auditStreamOptions = {
            abortSignal: new AbortController().signal,
            chunkSize: undefined,
            dataFormatId: 'dtv',
            encodingId: 'utf-8',
            hasHeaders: undefined,
            valueDelimiterId: ','
        } as const;
        const completeOptions: CompleteStreamAuditOptions = {
            countsLeadingRecord: false,
            dateOrderId: 'dayFirst',
            decimalSeparatorId: '.',
            declaredColumnConfigs: undefined,
            labels: []
        };

        async function auditStream(stream: ReadableStream<Uint8Array>, options: Partial<AuditStreamOptions> = {}): Promise<{ recordCounts: number[]; streamAudit: StreamAudit }> {
            const recordCounts: number[] = [];
            const auditing = new Tool(TOOL_CONFIGS, readerId).auditStream(stream, { ...auditStreamOptions, ...options });
            let result = await auditing.next();
            while (result.done !== true) {
                recordCounts.push(result.value.recordCount);
                result = await auditing.next();
            }
            return { recordCounts, streamAudit: result.value };
        }

        it('holds the first record back, counts the rest into their columns and reports what it read', async () => {
            const { recordCounts, streamAudit } = await auditStream(createStream('Name,Amount,When\nAda,"1,5",03/04/2024\n', 'Lin,2,\nNA,x,""\n'));

            expect(recordCounts).toEqual([2, 2]);
            expect(streamAudit.leadingRecord).toEqual(['Name', 'Amount', 'When']);
            expect(streamAudit.inferenceCounts).toEqual([{ 'string.plain': 2 }, { 'numeric.decimal': 1, 'numeric.integer': 1, 'string.plain': 1 }, { 'temporal.date': 1 }]);
            expect(streamAudit.summary).toMatchObject({ byteCount: 53, issueCount: 0, issues: [], lineCount: 5, recordCount: 4 });
            expect(streamAudit.summary.auditDuration).toBeGreaterThanOrEqual(0); // Timed apart from the read, so the caller can count it as auditing.

            const { columns, dataRecordCount } = streamAudit.complete({ ...completeOptions, labels: ['Name', 'Amount', 'When'] });

            expect(dataRecordCount).toBe(3);
            expect(columns.map(({ dataSubtypeId, dataTypeId }) => [dataTypeId, dataSubtypeId])).toEqual([
                ['string', 'plain'],
                ['string', 'plain'],
                ['temporal', 'date']
            ]);
            expect(columns[0]).toMatchObject({
                invalidValues: {},
                nullWordValueCount: 1,
                validDistinctValueCount: 3,
                validFrequentValues: { Ada: 1, Lin: 1, NA: 1 },
                validValueCount: 3
            });
            expect(columns[2]).toMatchObject({ blankValueCount: 1, dateOrderId: 'dayFirst', emptyValueCount: 1, formatIssueIds: ['dateOrderUnproven'], valueCount: 1 });
            expect(columns[2]?.validLowestValues).toEqual([['2024-04-03', 1]]);
            expect(Object.keys(columns[2]?.dateReadings ?? {})).toEqual(['dayFirst', 'monthFirst']);
            expect(columns[0]).not.toHaveProperty('decimalSeparatorId'); // An item the column does not have is left out, not null.
        });

        it('reads numbers with the locale’s decimal separator when the column proves neither, and gives both readings', async () => {
            const { streamAudit } = await auditStream(createStream('1,234;$5\n2,345;7 %\n3,456;8\n'), { hasHeaders: false, valueDelimiterId: ';' });

            expect(streamAudit.leadingRecord).toBeUndefined();

            const { columns, dataRecordCount } = streamAudit.complete({ ...completeOptions, decimalSeparatorId: ',' });

            expect(dataRecordCount).toBe(3);
            expect(columns[0]).toMatchObject({ dataSubtypeId: 'decimal', dataTypeId: 'numeric', decimalSeparatorId: ',', validMaxDecimals: 3, validMaxWholeDigits: 1 });
            expect(columns[0]?.numericReadings?.['.']).toMatchObject({ dataSubtypeId: 'integer', validMaxWholeDigits: 4 });
            expect(columns[1]).toMatchObject({ plainNumberValueCount: 2, unitCounts: [['$', 1], ['%', 1]], validValueCount: 3 }); // prettier-ignore
        });

        it('counts the record held back as data when told to, and keeps the columns of a header wider than its records', async () => {
            const counted = await auditStream(createStream('1\n2\n'));
            const wide = await auditStream(createStream('a,b\n1\n'));

            expect(counted.streamAudit.complete({ ...completeOptions, countsLeadingRecord: true })).toMatchObject({ columns: [{ validValueCount: 2 }], dataRecordCount: 2 });
            expect(wide.streamAudit.complete(completeOptions).columns.map(({ dataTypeId }) => dataTypeId)).toEqual(['numeric', 'unknown']);
        });

        it('takes the type a source declares for a column, and infers the type of a column it declares none for', async () => {
            const { streamAudit } = await auditStream(createStream('0123,1,x\n0456,2,3\n'), { hasHeaders: false });

            const { columns } = streamAudit.complete({
                ...completeOptions,
                declaredColumnConfigs: [
                    { dataSubtypeId: undefined, dataTypeId: 'string', label: undefined, name: 'code' },
                    { dataSubtypeId: undefined, dataTypeId: undefined, label: undefined, name: 'count' },
                    { dataSubtypeId: 'decimal', dataTypeId: 'numeric', label: undefined, name: 'amount' }
                ]
            });

            expect(columns[0]).toMatchObject({ dataSubtypeId: 'plain', dataTypeId: 'string', invalidValueCount: 0, isTypeDeclared: true });
            expect(columns[1]).toMatchObject({ dataSubtypeId: 'integer', dataTypeId: 'numeric' });
            expect(columns[1]?.isTypeDeclared).toBeUndefined();
            expect(columns[2]).toMatchObject({ dataSubtypeId: 'decimal', dataTypeId: 'numeric', invalidValueCount: 1, isTypeDeclared: true });
        });

        it('reads text that is not UTF-8 and leaves out a malformed record, as parseStream does', async () => {
            const { streamAudit } = await auditStream(createByteStream(Uint8Array.of(0x63, 0x61, 0x66, 0xe9, 0x0a, 0x61, 0x22, 0x62, 0x0a, 0x78, 0x0a)), {
                encodingId: 'windows-1252',
                hasHeaders: false
            });

            expect(streamAudit.summary).toMatchObject({ issueCount: 1, recordCount: 2 });
            expect(streamAudit.summary.issues[0]).toMatchObject({ id: 'INVALID_OPENING_QUOTE', lineNumber: 2 });
            expect(streamAudit.complete(completeOptions).columns[0]?.validFrequentValues).toEqual({ café: 1, x: 1 });
        });

        it('can be discarded without being completed', async () => {
            const { streamAudit } = await auditStream(createStream('1\n'));

            expect(() => {
                streamAudit.discard();
            }).not.toThrow();
        });

        it('rejects with the reason when aborted', async () => {
            const abortController = new AbortController();
            const stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new TextEncoder().encode('a\n'));
                }
            });
            setTimeout(() => {
                abortController.abort(new Error('Stopped.'));
            }, 0);

            await expect(auditStream(stream, { abortSignal: abortController.signal })).rejects.toThrow('Stopped.');
        });

        it('leaves no error unhandled when the read is stopped and the stream fails to cancel', async () => {
            const abortController = new AbortController();
            const stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new TextEncoder().encode('a\n'));
                },
                cancel(): void {
                    throw new Error('Cancel failed.');
                }
            });
            setTimeout(() => {
                abortController.abort(new Error('Stopped.'));
            }, 0);

            await expect(auditStream(stream, { abortSignal: abortController.signal })).rejects.toThrow('Stopped.');
        });
    });

    describe('convertStream', () => {
        const convertStreamOptions = {
            abortSignal: new AbortController().signal,
            chunkSize: undefined,
            dataFormatId: 'dtv',
            encodingId: 'utf-8',
            hasHeaders: true,
            valueDelimiterId: ';'
        } as const;

        async function convertStream(
            stream: ReadableStream<Uint8Array>,
            options: Partial<ConvertStreamOptions> & Pick<ConvertStreamOptions, 'columnConfigs'>
        ): Promise<{ chunks: ConvertedRecordsChunk[]; summary: ParseStreamSummary }> {
            const chunks: ConvertedRecordsChunk[] = [];
            const converting = new Tool(TOOL_CONFIGS, readerId).convertStream(stream, { ...convertStreamOptions, ...options });
            let result = await converting.next();
            while (result.done !== true) {
                chunks.push(result.value);
                result = await converting.next();
            }
            return { chunks, summary: result.value };
        }

        it('reads each value as its column’s type and leaves the header out', async () => {
            const columnConfigs = [
                buildColumn({ dataSubtypeId: 'plain', dataTypeId: 'string' }),
                buildColumn({ dataSubtypeId: 'decimal', dataTypeId: 'numeric', decimalSeparatorId: ',' }),
                buildColumn({ dataTypeId: 'boolean' }),
                buildColumn({ dataSubtypeId: 'date', dataTypeId: 'temporal', dateOrderId: 'dayFirst' }),
                buildColumn({ dataSubtypeId: 'bigint', dataTypeId: 'numeric' }),
                buildColumn({ dataTypeId: 'unknown' }),
                buildColumn({ dataSubtypeId: 'plain', dataTypeId: 'string', derivedFromColumnIndex: 1 })
            ];

            const { chunks, summary } = await convertStream(
                createStream('name;amount;ok;when;id;none\n é ;€1,5;yes;03/04/2024;9007199254740993;x\n', 'NULL;x;no;;1.5;\n"";50%;;20260101;7;\nshort\n'),
                { chunkSize: 1, columnConfigs }
            );

            expect(summary).toMatchObject({ issueCount: 0, recordCount: 5 });
            expect(summary.conversionDuration).toBeGreaterThanOrEqual(0); // Timed apart from the read, so the caller can count it as converting.
            expect(chunks.map(({ recordCount }) => recordCount)).toEqual([1, 3]);
            expect(chunks.map(({ headerRecord }) => headerRecord)).toEqual([['name', 'amount', 'ok', 'when', 'id', 'none'], undefined]);
            // 'x' fits no number and no column of no type, and '1.5' is not whole. 'NULL' and '""' are no value.
            expect(chunks.map(({ invalidValueCounts }) => invalidValueCounts)).toEqual([
                [0, 0, 0, 0, 0, 1, 0],
                [0, 1, 0, 0, 1, 0, 0]
            ]);
            expect(chunks[1]?.columns[1]).toEqual({ bigInts: new BigInt64Array(0), numbers: Float64Array.of(0, 0.5, 0), states: Uint8Array.of(0, 1, 0), typeId: 'numeric' });
            expect(chunks.flatMap((chunk) => transpose(listChunkValues(chunk)))).toEqual([
                [' é ', 1.5, true, new Date('2024-04-03T00:00:00Z'), 9_007_199_254_740_993n, null, '€'],
                [null, null, false, null, null, null, null],
                ['', 0.5, null, new Date('2026-01-01T00:00:00Z'), 7, null, '%'],
                ['short', null, null, null, null, null, null]
            ]);
        });

        it('gathers records into chunks of at least the chunk size, with the rest in the last', async () => {
            const columnConfigs = [buildColumn({ dataSubtypeId: 'decimal', dataTypeId: 'numeric' })];

            const gathered = await convertStream(createStream('n\n1\n', '2\n3\n', '4\n'), { chunkSize: 2, columnConfigs });
            const whole = await convertStream(createStream('n\n1\n', '2\n3\n', '4\n'), { columnConfigs });

            expect(gathered.chunks.map(({ recordCount }) => recordCount)).toEqual([3, 1]);
            expect(gathered.chunks.map(({ headerRecord }) => headerRecord)).toEqual([['n'], undefined]);
            expect(gathered.chunks.map((chunk) => listChunkValues(chunk))).toEqual([[[1, 2, 3]], [[4]]]);
            expect(whole.chunks.map(({ recordCount }) => recordCount)).toEqual([4]);
        });

        it('reads blank values and null words in a text column as no value only when the column says so', async () => {
            const kept = await convertStream(createStream('NA\n""\n'), { columnConfigs: [buildColumn({ dataTypeId: 'string' })], hasHeaders: false });
            const emptied = await convertStream(createStream('NA\n""\n'), {
                columnConfigs: [buildColumn({ blankValuesAreEmpty: true, dataTypeId: 'string', nullWordsAreEmpty: true })],
                hasHeaders: false
            });

            expect(kept.chunks.flatMap((chunk) => listChunkValues(chunk))).toEqual([['NA', '']]);
            expect(emptied.chunks.flatMap((chunk) => listChunkValues(chunk))).toEqual([[null, null]]);
        });

        it('hands over the header of an item with no record under it, with null for a value with nothing written', async () => {
            const columnConfigs = [buildColumn({ dataTypeId: 'string' }), buildColumn({ dataTypeId: 'numeric' })];

            const { chunks } = await convertStream(createStream('name;;""\n'), { columnConfigs });

            expect(chunks).toMatchObject([{ recordCount: 0 }]);
            expect(chunks[0]?.headerRecord).toEqual(['name', null, '']); // Nothing written is null, and an empty quoted value is empty text.
        });

        it('hands each column over as Arrow keeps it when the store takes Arrow columns', async () => {
            const columnConfigs = [
                buildColumn({ dataTypeId: 'string' }),
                buildColumn({ dataTypeId: 'boolean' }),
                buildColumn({ dataSubtypeId: 'decimal', dataTypeId: 'numeric' }),
                buildColumn({ dataSubtypeId: 'integer', dataTypeId: 'numeric' }),
                buildColumn({ dataSubtypeId: 'date', dataTypeId: 'temporal' }),
                buildColumn({ dataSubtypeId: 'time', dataTypeId: 'temporal' }),
                buildColumn({ dataSubtypeId: 'dateTime', dataTypeId: 'temporal' }),
                buildColumn({ dataTypeId: 'unknown' })
            ];
            const text = 'café;true;1.5;7;2024-03-01;12:00:00;2024-03-01T12:00:00Z;x\n;;;;;;;\nab;false;2;9007199254740993;1969-12-31;00:00:01;1969-12-31T23:59:59Z;\n';

            const { chunks } = await convertStream(createStream(text), { columnConfigs, hasHeaders: false, requiresArrowColumns: true });

            const presence = { nullCount: 1, typeId: 'arrow', validity: Uint8Array.of(0b101) };
            expect(chunks).toHaveLength(1);
            expect(chunks[0]?.recordCount).toBe(3);
            expect(chunks[0]?.columns).toEqual([
                { ...presence, arrowTypeId: 'utf-8', data: new TextEncoder().encode('caféab'), valueOffsets: Int32Array.of(0, 5, 5, 7) },
                { ...presence, arrowTypeId: 'bool', data: Uint8Array.of(0b001) },
                { ...presence, arrowTypeId: 'float64', data: Float64Array.of(1.5, 0, 2) },
                { ...presence, arrowTypeId: 'int64', data: BigInt64Array.of(7n, 0n, 9_007_199_254_740_993n) },
                { ...presence, arrowTypeId: 'dateDay', data: Int32Array.of(19_783, 0, -1) },
                { ...presence, arrowTypeId: 'timeMillisecond', data: Int32Array.of(43_200_000, 0, 1000) },
                { ...presence, arrowTypeId: 'timestampMillisecond', data: BigInt64Array.of(1_709_294_400_000n, 0n, -1000n) },
                { typeId: 'unknown' }
            ]);
        });

        it('rejects with the reason when aborted', async () => {
            const abortController = new AbortController();
            const stream = new ReadableStream<Uint8Array>({
                start(controller): void {
                    controller.enqueue(new TextEncoder().encode('a\n'));
                }
            });
            setTimeout(() => {
                abortController.abort(new Error('Stopped.'));
            }, 0);

            await expect(convertStream(stream, { abortSignal: abortController.signal, columnConfigs: [] })).rejects.toThrow('Stopped.');
        });
    });
});

// 'simdCsv' takes only the lines it reads as 'csvCore' would and leaves the rest to it, so the two must agree, and each
// must read the text the same wherever it is split into chunks: inside a quote, a line ending, a character, or a record
// only 'csvCore' can read.
describe('Tool readers', () => {
    const parseStreamOptions = { abortSignal: new AbortController().signal, chunkSize: undefined, dataFormatId: 'dtv', encodingId: 'utf-8', valueDelimiterId: ',' } as const;
    const encoder = new TextEncoder();

    async function parseStream(readerId: ReaderId, chunks: Uint8Array[]): Promise<{ records: ParsedRecord[]; summary: ParseStreamSummary }> {
        const records: ParsedRecord[] = [];
        const parsing = new Tool(TOOL_CONFIGS, readerId).parseStream(createByteStream(...chunks), parseStreamOptions);
        let result = await parsing.next();
        while (result.done !== true) {
            records.push(...result.value.records);
            result = await parsing.next();
        }
        return { records, summary: result.value };
    }

    beforeAll(async () => {
        const wasmBytes = await readFile(WASM_URL);
        vi.stubGlobal(
            'fetch',
            vi.fn(() => Promise.resolve(new Response(wasmBytes, { headers: { 'Content-Type': 'application/wasm' } })))
        );
    });

    it.each([
        ['plain values', encoder.encode('a,b,c\n1,2,3\n,,\n4,5,6\n')],
        ['no final line ending', encoder.encode('a,b\n1,2\n3,4')],
        ['Windows line endings', encoder.encode('a,b\r\n1,2\r\n"x","y"\r\n\r\n3,4\r\n')],
        ['old Mac line endings', encoder.encode('a,b\r1,2\r\r3,4\r')],
        ['mixed line endings', encoder.encode('a,b\n\r1,2\r\n3\r4\n\n\n5,6\r\n\n')],
        ['blank and space-only lines', encoder.encode('\n\na,b\n\n \n1,2\n\n')],
        ['quoted values', encoder.encode('"a","b,c",d\n"1\n2","3\r\n4",""\n"",,"x"\n')],
        ['escaped quotes', encoder.encode('"a""b","""",c\n"""x""","y""\n""z",""\n')],
        ['a quote in the middle of a value', encoder.encode('a,b\njoh"n,landis\nbéatrice,babka\n1,2\n')],
        ['text after a closing quote', encoder.encode('a,b\n"x"y,1\n"p" ,2\n"q""r"s,3\n4,5\n')],
        ['a quote never closed', encoder.encode('a,b\n1,2\n"x,3\n4,5\n6,7\n')],
        ['characters of several bytes', encoder.encode('é,日本\n😀,"ñ,ü"\nα,"β\nγ"\n')],
        ['a byte order mark', Uint8Array.of(0xef, 0xbb, 0xbf, ...encoder.encode('a,b\n1,2\n'))],
        ['a byte order mark inside the text', Uint8Array.of(...encoder.encode('a,b\n'), 0xef, 0xbb, 0xbf, ...encoder.encode('1,2\n3,'), 0xef, 0xbb, 0xbf, ...encoder.encode('4\n'))],
        ['bytes that are not text', Uint8Array.of(...encoder.encode('a,b\n1,'), 0xff, 0xfe, ...encoder.encode('\n"x'), 0xc3, ...encoder.encode('",2\n3,4\n'))]
    ])('give the same records and summary for %s, wherever the text is split', async (_, bytes) => {
        const expected = await parseStream('csvCore', [bytes]);
        expect(await parseStream('simdCsv', [bytes])).toEqual(expected);
        for (let firstEnd = 0; firstEnd <= bytes.length; firstEnd++) {
            for (let secondEnd = firstEnd; secondEnd <= bytes.length; secondEnd++) {
                const chunks = [bytes.subarray(0, firstEnd), bytes.subarray(firstEnd, secondEnd), bytes.subarray(secondEnd)];
                const split = `split at ${String(firstEnd)} and ${String(secondEnd)}`;
                expect(await parseStream('csvCore', chunks), `csvCore ${split}`).toEqual(expected);
                expect(await parseStream('simdCsv', chunks), `simdCsv ${split}`).toEqual(expected);
            }
        }
    });
});
