// ── External Dependencies & Registrations
import { readFile } from 'node:fs/promises';
import { beforeAll, describe, expect, it, vi } from 'vitest';

// ── Local Framework
import { Tool } from '@/index';

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

// The real Rust parser runs, built by 'npm run build' first. Its loader fetches the '.wasm' file beside it, which Node
// cannot do for a file URL, so fetch is stubbed to read it from disk.
const WASM_URL = new URL('../rust/dpuse_tool_rust_csv_core_parser/pkg/dpuse_tool_rust_csv_core_parser_bg.wasm', import.meta.url);

// ── Tests ────────────────────────────────────────────────────────────────────────────────────────────────────────────

describe('Tool', () => {
    beforeAll(async () => {
        const wasmBytes = await readFile(WASM_URL);
        vi.stubGlobal(
            'fetch',
            vi.fn(() => Promise.resolve(new Response(wasmBytes, { headers: { 'Content-Type': 'application/wasm' } })))
        );
    });

    describe.each(['processWithChunks', 'processWithTransferableStream'] as const)('%s', (methodName) => {
        it('counts every row of a large file delivered in many chunks', async () => {
            const summary = await new Tool([])[methodName](createChunkedStream(buildCsv(10_000), 500));

            expect(summary.processedRowCount).toBe(10_000);
            expect(summary.failedRowCount).toBe(0);
        });

        // Chunk boundaries fall inside rows, so the parser must carry a partial row over to the next chunk.
        it('counts rows split across chunks', async () => {
            const summary = await new Tool([])[methodName](createChunkedStream('id,name,value\n1,Row1,10\n2,Row2,20\n3,Row3,30\n4,Row4,40\n5,Row5,50', 20));

            expect(summary.processedRowCount).toBe(5);
            expect(summary.failedRowCount).toBe(0);
        });

        it('counts no rows in an empty file', async () => {
            const summary = await new Tool([])[methodName](createChunkedStream(''));

            expect(summary.processedRowCount).toBe(0);
        });

        it('counts no rows in a file with only a header row', async () => {
            const summary = await new Tool([])[methodName](createChunkedStream('name,age,city'));

            expect(summary.processedRowCount).toBe(0);
        });

        it('leaves blank lines out of the count', async () => {
            const summary = await new Tool([])[methodName](createChunkedStream('name,age,city\nJohn,25,London\n\nJane,30,Paris'));

            expect(summary.processedRowCount).toBe(2);
        });

        it('counts 50,000 rows in under 5 seconds', async () => {
            const stream = createChunkedStream(buildCsv(50_000));

            const startTime = performance.now();
            const summary = await new Tool([])[methodName](stream);

            expect(summary.processedRowCount).toBe(50_000);
            expect(summary.failedRowCount).toBe(0);
            expect(performance.now() - startTime).toBeLessThan(5000);
        });
    });
});

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

function buildCsv(rowCount: number): string {
    let csv = 'id,name,email,age\n';
    for (let index = 0; index < rowCount; index++) {
        csv += `${String(index)},User${String(index)},user${String(index)}@example.com,${String(20 + (index % 60))}\n`;
    }
    return csv;
}

// Delivers the text in chunks of 'chunkSize' bytes, or as one chunk when no size is given.
function createChunkedStream(content: string, chunkSize?: number): ReadableStream<Uint8Array> {
    const bytes = new TextEncoder().encode(content);
    const size = chunkSize ?? Math.max(bytes.length, 1);
    return new ReadableStream({
        start(controller): void {
            for (let offset = 0; offset < bytes.length; offset += size) controller.enqueue(bytes.slice(offset, offset + size));
            controller.close();
        }
    });
}
