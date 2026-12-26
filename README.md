# DPUse Rust Core CSV Parser Tool

<!-- OPENING_START -->

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)
[![CI](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/actions/workflows/ci.yml/badge.svg)](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/actions/workflows/ci.yml)
[![CodeQL](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/actions/workflows/codeql.yml/badge.svg)](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/security/code-scanning)
![Coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fdpuse%2Fdpuse-tool-rust-csv-core-parser%2Fmain%2Fcode-health-reports%2Fvitest%2Fbadge.json)
[![DPUse version](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fapi.dpuse.app%2Fconfigs%2Fdpuse-tool-rust-csv-core-parser&query=%24.data.version&prefix=v&label=DPUse&color=blue)](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/releases/latest)

CSV parser tool with Rust/WASM core for high-performance streaming

[Report a Vulnerability](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/security/advisories/new) · [Open an Issue](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/issues)

## About DPUse

DPUse (Data Positioning & Use) is a browser-based app that gathers your data and puts it in context. You can then explore it through ready-made presentations or follow recipes to build your own data apps.

Read more in [About DPUse](https://www.dpuse.app/guide/getting-started/what-is-dpuse).

## Introduction

...

<!-- OPENING_END -->

A high-performance CSV parsing tool with Rust/WebAssembly core for the Data Positioning platform. Provides streaming CSV processing with automatic fallback for browsers without transferable ReadableStream support.

## Features

- **High Performance**: Rust/WASM core using `csv-core` for efficient parsing
- **Dual Mode Processing**:
    - **Stream Mode**: For Chromium-based browsers with transferable ReadableStream support
    - **Chunk Mode**: Fallback for Safari (iOS & macOS) without transferable stream support
- **Progressive Callbacks**: Real-time progress updates during processing
- **Single Load**: Dynamically loaded once and shared across all connectors
- **Memory Efficient**: Streaming architecture processes large files without loading entire content into memory

<!-- USAGE_START -->

## Usage

This tool is automatically uploaded to the DPUse Engine cloud once released and becomes instantly available to all new browser app instances, with existing instances notified of the update.

You may view or clone this repository for your own purposes, such as building a new, similar tool, though there is currently no process to accept third-party tools into DPUse at this stage.

```bash
git clone https://github.com/dpuse/dpuse-tool-rust-csv-core-parser.git
cd dpuse-tool-rust-csv-core-parser
npm install
```

_Requires [Node.js](https://nodejs.org/) 26 or later, [npm](https://www.npmjs.com/) 12 or later, and [TypeScript](https://www.typescriptlang.org/) 6.0.3 or a later 6.0 release. Later versions, including TypeScript 7, are not supported yet._

This repository is managed using the common set of actions provided by [@dpuse/dpuse-development](https://github.com/dpuse/dpuse-development). See the `scripts` block in [package.json](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/package.json) for details.

### Release Status

DPUse is a new product, and this tool is a release candidate: complete and in use across DPUse, but not yet at its first stable release.

Every release is listed on the [Releases](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/releases) page.

<!-- USAGE_END -->

```bash
# Install dependencies
npm install

# Build Rust WASM module
npm run build:wasm

# Build TypeScript + bundle WASM
npm run build
```

Prerequisites:

- Node.js 26+
- Rust toolchain
- `wasm-pack` CLI: `curl https://rustwasm.github.io/wasm-pack/installer/init.sh -sSf | sh`

The tool encapsulates:

- **Rust Core** (`rust/dpuse_tool_rust_csv_core_parser`): Low-level CSV parsing with `csv-core`
- **TypeScript Wrapper** (`src/index.ts`): Browser-friendly API with automatic mode selection
- **WASM Binary**: Compiled once, bundled with the tool

### Example

The tool is designed to be loaded dynamically by connectors:

```typescript
import { loadTool } from '@dpuse/dpuse-shared/component/tool';
import type { Tool as RustCsvCoreTool } from '@dpuse/dpuse-tool-rust-csv-core-parser';

// Load the tool (loaded once, shared across all uses)
const csvTool = await loadTool<RustCsvCoreTool>(toolConfigs, 'rust-csv-core');

// Process with transferable streams (Chromium)
const result = await csvTool.processWithTransferableStream(readableStream, { delimiter: ',', hasHeaders: true }, (rowCount) => console.log(`Processed ${rowCount} rows`));

// Process with chunks (Safari fallback)
const result = await csvTool.processWithChunks(readableStream, { delimiter: ',', hasHeaders: true }, (rowCount) => console.log(`Processed ${rowCount} rows`));
```

Structure:

```bash
dpuse-tool-rust-csv-core-parser/
├── src/
│   └── index.ts              # TypeScript API wrapper
├── rust/
│   └── dpuse_tool_rust_csv_core_parser/
│       ├── src/
│       │   └── lib.rs         # Rust CSV core
│       ├── pkg/               # Generated WASM (gitignored)
│       └── Cargo.toml
├── dist/                      # Built package (gitignored)
├── package.json
├── tsconfig.json
└── vite.config.ts
```

<!-- DEPENDENCY_LICENSES_START -->

## Dependency Licenses

License data is updated each time `npm run document` is run, using [CycloneDX](https://github.com/CycloneDX/cyclonedx-node-npm) and [cargo tree](https://doc.rust-lang.org/cargo/commands/cargo-tree.html). The following table lists every package whose code, styles or assets are included in this project's build, as recorded by the build itself. Modules loaded at run time are not included; each documents its own. It also lists every Rust crate compiled into its WebAssembly, as resolved by Cargo; macros and other crates used only while compiling put none of their code in it, so are left out. These dependencies have been checked and confirmed to use MIT or Unicode-3.0, all of which allow commercial use. All are used as published. Where the build has to adjust a dependency so it can be bundled, the adjustment only affects how its files are located and loaded, never what the code does. Developers cloning this repository should independently verify development dependencies.

| Type       | Dependency                                                                                      | Version | License(s)                          | Document                                                                                                                                                                                                                                                                                                                                                                                                                        |
| :--------- | :---------------------------------------------------------------------------------------------- | :-----: | :---------------------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| JavaScript | [@dpuse/dpuse-shared](https://github.com/dpuse/dpuse-shared)                                    | 1.0.294 | MIT                                 | [LICENSE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/@dpuse/dpuse-shared@1.0.294-LICENSE.txt)                                                                                                                                                                                                                                                                                        |
| JavaScript | [valibot](https://github.com/open-circle/valibot)                                               |  1.6.0  | MIT                                 | [LICENSE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/valibot@1.6.0-LICENSE.txt)                                                                                                                                                                                                                                                                                                      |
| Rust       | [cfg-if](https://github.com/rust-lang/cfg-if)                                                   |  1.0.4  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/cfg-if@1.0.4-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/cfg-if@1.0.4-LICENSE-MIT)                                                                                                                                                               |
| Rust       | [console_error_panic_hook](https://github.com/rustwasm/console_error_panic_hook)                |  0.1.7  | Apache-2.0/MIT                      | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/console_error_panic_hook@0.1.7-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/console_error_panic_hook@0.1.7-LICENSE-MIT)                                                                                                                           |
| Rust       | [csv-core](https://github.com/BurntSushi/rust-csv)                                              | 0.1.13  | Unlicense/MIT                       | [COPYING](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/csv-core@0.1.13-COPYING) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/csv-core@0.1.13-LICENSE-MIT) [UNLICENSE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/csv-core@0.1.13-UNLICENSE)                                          |
| Rust       | [futures](https://github.com/rust-lang/futures-rs)                                              | 0.3.32  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures@0.3.32-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures@0.3.32-LICENSE-MIT)                                                                                                                                                           |
| Rust       | [futures-channel](https://github.com/rust-lang/futures-rs)                                      | 0.3.32  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-channel@0.3.32-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-channel@0.3.32-LICENSE-MIT)                                                                                                                                           |
| Rust       | [futures-core](https://github.com/rust-lang/futures-rs)                                         | 0.3.32  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-core@0.3.32-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-core@0.3.32-LICENSE-MIT)                                                                                                                                                 |
| Rust       | [futures-executor](https://github.com/rust-lang/futures-rs)                                     | 0.3.32  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-executor@0.3.32-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-executor@0.3.32-LICENSE-MIT)                                                                                                                                         |
| Rust       | [futures-io](https://github.com/rust-lang/futures-rs)                                           | 0.3.32  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-io@0.3.32-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-io@0.3.32-LICENSE-MIT)                                                                                                                                                     |
| Rust       | [futures-sink](https://github.com/rust-lang/futures-rs)                                         | 0.3.32  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-sink@0.3.32-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-sink@0.3.32-LICENSE-MIT)                                                                                                                                                 |
| Rust       | [futures-task](https://github.com/rust-lang/futures-rs)                                         | 0.3.32  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-task@0.3.32-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-task@0.3.32-LICENSE-MIT)                                                                                                                                                 |
| Rust       | [futures-util](https://github.com/rust-lang/futures-rs)                                         | 0.3.32  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-util@0.3.32-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/futures-util@0.3.32-LICENSE-MIT)                                                                                                                                                 |
| Rust       | [js-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys)                | 0.3.91  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/js-sys@0.3.91-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/js-sys@0.3.91-LICENSE-MIT)                                                                                                                                                             |
| Rust       | [memchr](https://github.com/BurntSushi/memchr)                                                  |  2.8.0  | Unlicense OR MIT                    | [COPYING](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/memchr@2.8.0-COPYING) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/memchr@2.8.0-LICENSE-MIT) [UNLICENSE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/memchr@2.8.0-UNLICENSE)                                                   |
| Rust       | [once_cell](https://github.com/matklad/once_cell)                                               | 1.21.4  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/once_cell@1.21.4-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/once_cell@1.21.4-LICENSE-MIT)                                                                                                                                                       |
| Rust       | [pin-project-lite](https://github.com/taiki-e/pin-project-lite)                                 | 0.2.17  | Apache-2.0 OR MIT                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/pin-project-lite@0.2.17-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/pin-project-lite@0.2.17-LICENSE-MIT)                                                                                                                                         |
| Rust       | [rustc-hash](https://github.com/rust-lang/rustc-hash)                                           |  2.1.5  | Apache-2.0 OR MIT                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/rustc-hash@2.1.5-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/rustc-hash@2.1.5-LICENSE-MIT)                                                                                                                                                       |
| Rust       | [serde](https://github.com/serde-rs/serde)                                                      | 1.0.228 | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/serde@1.0.228-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/serde@1.0.228-LICENSE-MIT)                                                                                                                                                             |
| Rust       | [serde_core](https://github.com/serde-rs/serde)                                                 | 1.0.228 | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/serde_core@1.0.228-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/serde_core@1.0.228-LICENSE-MIT)                                                                                                                                                   |
| Rust       | [serde-wasm-bindgen](https://github.com/RReverser/serde-wasm-bindgen)                           |  0.6.5  | MIT                                 | [LICENSE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/serde-wasm-bindgen@0.6.5-LICENSE)                                                                                                                                                                                                                                                                                               |
| Rust       | [slab](https://github.com/tokio-rs/slab)                                                        | 0.4.12  | MIT                                 | [LICENSE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/slab@0.4.12-LICENSE)                                                                                                                                                                                                                                                                                                            |
| Rust       | [unicode-ident](https://github.com/dtolnay/unicode-ident)                                       | 1.0.24  | (MIT OR Apache-2.0) AND Unicode-3.0 | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/unicode-ident@1.0.24-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/unicode-ident@1.0.24-LICENSE-MIT) [LICENSE-UNICODE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/unicode-ident@1.0.24-LICENSE-UNICODE) |
| Rust       | [wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)                                    | 0.2.114 | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/wasm-bindgen@0.2.114-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/wasm-bindgen@0.2.114-LICENSE-MIT)                                                                                                                                               |
| Rust       | [wasm-bindgen-futures](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/futures) | 0.4.64  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/wasm-bindgen-futures@0.4.64-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/wasm-bindgen-futures@0.4.64-LICENSE-MIT)                                                                                                                                 |
| Rust       | [wasm-bindgen-shared](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/shared)   | 0.2.114 | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/wasm-bindgen-shared@0.2.114-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/wasm-bindgen-shared@0.2.114-LICENSE-MIT)                                                                                                                                 |
| Rust       | [wasm-streams](https://github.com/MattiasBuelens/wasm-streams/)                                 |  0.4.2  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/wasm-streams@0.4.2-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/wasm-streams@0.4.2-LICENSE-MIT)                                                                                                                                                   |
| Rust       | [web-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/web-sys)              | 0.3.91  | MIT OR Apache-2.0                   | [LICENSE-APACHE](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/web-sys@0.3.91-LICENSE-APACHE) [LICENSE-MIT](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/blob/main/licenses/downloads/web-sys@0.3.91-LICENSE-MIT)                                                                                                                                                           |

### Dependency Tree

The dependency tree below shows how each package in the table above is reached — direct and transitive — along with its installed version, release date, and update status. A package that does not ship itself, such as one whose parts are bundled separately, is left out and what ships beneath it is shown in its place. Packages flagged ❗ have a newer version available; ⚠️ indicates a package that hasn't been updated in the last 6 months or longer. Neither flag necessarily indicates a problem: we let new releases stabilise before upgrading, and some packages are mature and stable (have limited or no dependencies), so they require no active development.

#### JavaScript

- **[@dpuse/dpuse-shared](https://github.com/dpuse/dpuse-shared)** 1.0.294 — this month: 2026-12-26
    - **[valibot](https://github.com/open-circle/valibot)** 1.6.0 — this month: 2026-12-04

#### Rust

- **dpuse-csv-parser-shared** 0.1.0 — this project's Rust code, compiled into its WebAssembly
    - **[rustc-hash](https://github.com/rust-lang/rustc-hash)** 2.1.5 — this month: 2026-12-15
    - **[serde](https://github.com/serde-rs/serde)** 1.0.228 — 14 mths ago: 2025-09-27 ⚠️ → latest: 1.0.230 — this month: 2026-12-08 ❗
        - **[serde_core](https://github.com/serde-rs/serde)** 1.0.228 — 14 mths ago: 2025-09-27 ⚠️ → latest: 1.0.230 — this month: 2026-12-08 ❗
    - **[serde-wasm-bindgen](https://github.com/RReverser/serde-wasm-bindgen)** 0.6.5 — 33 mths ago: 2024-02-27 ⚠️
        - **[js-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys)** 0.3.91 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.3.108 — this month: 2026-12-24 ❗
            - **[once_cell](https://github.com/matklad/once_cell)** 1.21.4 — 9 mths ago: 2026-03-12 ⚠️
            - **[wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗
                - **[cfg-if](https://github.com/rust-lang/cfg-if)** 1.0.4 — 14 mths ago: 2025-10-15 ⚠️ → latest: 1.0.5 — 3 mths ago: 2026-09-16 ❗
                - **[once_cell](https://github.com/matklad/once_cell)** 1.21.4 — 9 mths ago: 2026-03-12 ⚠️
                - **[wasm-bindgen-shared](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/shared)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗
                    - **[unicode-ident](https://github.com/dtolnay/unicode-ident)** 1.0.24 — 10 mths ago: 2026-02-16 ⚠️ → latest: 1.0.27 — 2 mths ago: 2026-10-12 ❗
        - **[serde](https://github.com/serde-rs/serde)** 1.0.228 — 14 mths ago: 2025-09-27 ⚠️ → latest: 1.0.230 — this month: 2026-12-08 ❗
        - **[wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗
    - **[wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗
- **dpuse-tool-rust-csv-core-parser** 0.1.0 — this project's Rust code, compiled into its WebAssembly
    - **[console_error_panic_hook](https://github.com/rustwasm/console_error_panic_hook)** 0.1.7 — 62 mths ago: 2021-10-11 ⚠️
        - **[cfg-if](https://github.com/rust-lang/cfg-if)** 1.0.4 — 14 mths ago: 2025-10-15 ⚠️ → latest: 1.0.5 — 3 mths ago: 2026-09-16 ❗
        - **[wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗
    - **[csv-core](https://github.com/BurntSushi/rust-csv)** 0.1.13 — 14 mths ago: 2025-10-17 ⚠️
        - **[memchr](https://github.com/BurntSushi/memchr)** 2.8.0 — 10 mths ago: 2026-02-06 ⚠️ → latest: 2.8.4 — this month: 2026-12-06 ❗
    - **dpuse-csv-parser-shared** 0.1.0 — this project's Rust code, compiled into its WebAssembly
    - **[futures](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
        - **[futures-channel](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
            - **[futures-core](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
            - **[futures-sink](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
        - **[futures-core](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
        - **[futures-executor](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
            - **[futures-core](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
            - **[futures-task](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
            - **[futures-util](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
                - **[futures-channel](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
                - **[futures-core](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
                - **[futures-io](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
                - **[futures-sink](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
                - **[futures-task](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
                - **[memchr](https://github.com/BurntSushi/memchr)** 2.8.0 — 10 mths ago: 2026-02-06 ⚠️ → latest: 2.8.4 — this month: 2026-12-06 ❗
                - **[pin-project-lite](https://github.com/taiki-e/pin-project-lite)** 0.2.17 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.19 — this month: 2026-12-02 ❗
                - **[slab](https://github.com/tokio-rs/slab)** 0.4.12 — 10 mths ago: 2026-01-31 ⚠️
        - **[futures-io](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
        - **[futures-sink](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
        - **[futures-task](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
        - **[futures-util](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
    - **[js-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys)** 0.3.91 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.3.108 — this month: 2026-12-24 ❗
    - **[serde-wasm-bindgen](https://github.com/RReverser/serde-wasm-bindgen)** 0.6.5 — 33 mths ago: 2024-02-27 ⚠️
    - **[wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗
    - **[wasm-bindgen-futures](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/futures)** 0.4.64 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.4.81 — this month: 2026-12-24 ❗
        - **[cfg-if](https://github.com/rust-lang/cfg-if)** 1.0.4 — 14 mths ago: 2025-10-15 ⚠️ → latest: 1.0.5 — 3 mths ago: 2026-09-16 ❗
        - **[futures-util](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
        - **[js-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys)** 0.3.91 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.3.108 — this month: 2026-12-24 ❗
        - **[once_cell](https://github.com/matklad/once_cell)** 1.21.4 — 9 mths ago: 2026-03-12 ⚠️
        - **[wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗
    - **[wasm-streams](https://github.com/MattiasBuelens/wasm-streams/)** 0.4.2 — 26 mths ago: 2024-10-25 ⚠️ → latest: 0.7.1 — 1 mth ago: 2026-11-08 ❗
        - **[futures-util](https://github.com/rust-lang/futures-rs)** 0.3.32 — 10 mths ago: 2026-02-15 ⚠️ → latest: 0.3.34 — 4 mths ago: 2026-08-11 ❗
        - **[js-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys)** 0.3.91 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.3.108 — this month: 2026-12-24 ❗
        - **[wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗
        - **[wasm-bindgen-futures](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/futures)** 0.4.64 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.4.81 — this month: 2026-12-24 ❗
        - **[web-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/web-sys)** 0.3.91 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.3.108 — this month: 2026-12-24 ❗
            - **[js-sys](https://github.com/wasm-bindgen/wasm-bindgen/tree/master/crates/js-sys)** 0.3.91 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.3.108 — this month: 2026-12-24 ❗
            - **[wasm-bindgen](https://github.com/wasm-bindgen/wasm-bindgen)** 0.2.114 — 9 mths ago: 2026-02-27 ⚠️ → latest: 0.2.131 — this month: 2026-12-24 ❗

<!-- DEPENDENCY_LICENSES_END -->

<!-- BUNDLE_START -->

## Bundle Analysis

This report is updated with each release, from the bundle the release builds, using [Sonda](https://sonda.dev/), which analyses final source maps to reveal the actual effects of tree-shaking and minification rather than relying on pre-build estimates.

_Note: Sonda's Vite reports currently exclude CSS files, since Vite does not generate source maps for CSS._

| Chunk/Module/File                                                     | Composition                                                                                     |
| :-------------------------------------------------------------------- | :---------------------------------------------------------------------------------------------- |
| **All 2 files**                                                       | 660.1&nbsp;kB&nbsp;·&nbsp;gzip&nbsp;263.6&nbsp;kB                                               |
| **dist/dpuse_tool_rust_csv_core_parser-D5fw9MhG.js**                  | 621.0&nbsp;kB&nbsp;·&nbsp;gzip&nbsp;254.5&nbsp;kB&nbsp;·&nbsp;94.1%&nbsp;of&nbsp;the&nbsp;build |
| &nbsp;&nbsp;&nbsp;&nbsp;(Rust WebAssembly as base64, 445.9 kB binary) | `███████████████████░`&nbsp;95.7%&nbsp;·&nbsp;594.6&nbsp;kB                                     |
| &nbsp;&nbsp;&nbsp;&nbsp;wasm → ….js                                   | `█░░░░░░░░░░░░░░░░░░░`&nbsp;3.9%&nbsp;·&nbsp;24.4&nbsp;kB                                       |
| &nbsp;&nbsp;&nbsp;&nbsp;(bundler output, whitespace & JSON)           | `░░░░░░░░░░░░░░░░░░░░`&nbsp;0.3%&nbsp;·&nbsp;2.0&nbsp;kB                                        |
| **dist/dpuse-tool-rust-csv-core-parser.es.js**                        | 39.1&nbsp;kB&nbsp;·&nbsp;gzip&nbsp;9.2&nbsp;kB&nbsp;·&nbsp;5.9%&nbsp;of&nbsp;the&nbsp;build     |
| &nbsp;&nbsp;&nbsp;&nbsp;@dpuse/dpuse-shared → dist/dpuse-shared.es.js | `█████████████░░░░░░░`&nbsp;65.6%&nbsp;·&nbsp;25.7&nbsp;kB                                      |
| &nbsp;&nbsp;&nbsp;&nbsp;src → index.ts                                | `█████░░░░░░░░░░░░░░░`&nbsp;25.3%&nbsp;·&nbsp;9.9&nbsp;kB                                       |
| &nbsp;&nbsp;&nbsp;&nbsp;(bundler output, whitespace & JSON)           | `██░░░░░░░░░░░░░░░░░░`&nbsp;9.1%&nbsp;·&nbsp;3.6&nbsp;kB                                        |

Bars show each row's share of its output file.

(Rust WebAssembly as base64…) = the compiled Rust code, embedded as base64 text, about a third larger than the binary it decodes to, which is the size given.

(bundler output, whitespace & JSON) = bytes Sonda can't trace to a source file: whitespace (indentation and line breaks), code the bundler generates (region comments, the combined import/export lines, its small runtime helper and wrappers), and imported JSON such as `config.json`, which the bundler doesn't map. The JSON and the generated code are real bytes that ship; the whitespace mostly disappears once compressed.

<!-- BUNDLE_END -->

<!-- QUALITY_SECURITY_START -->

## Quality & Security

This section is updated each time `npm run document` is run. Settings come from the repository's workflow files and GitHub. Test coverage and the Fallow score are measured at the same time.

### Testing

| Check                | Status | What it does                                                                                                                                                                                             |
| :------------------- | :----- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Unit tests           | ✅ On  | [Vitest](https://vitest.dev) runs the unit tests. Part of the [CI workflow](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/actions/workflows/ci.yml) on every push and pull request to `main`. |
| Property-based tests | ❌ Off | [fast-check](https://fast-check.dev) runs many random inputs per test to find edge cases, alongside the unit tests.                                                                                      |
| Test coverage        | ✅ On  | [Vitest's V8 coverage](https://vitest.dev/guide/coverage) measures the share of source lines the unit tests run.                                                                                         |

### Code Quality

| Check         | Status | What it does                                                                                                                                                                                                                                                                                                                     |
| :------------ | :----- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Linting       | ✅ On  | [ESLint](https://eslint.org) checks the code for errors and style problems, and the [TypeScript](https://www.typescriptlang.org/) compiler type-checks the whole project. Part of the [CI workflow](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/actions/workflows/ci.yml) on every push and pull request to `main`. |
| Code analysis | ❌ Off | [SonarCloud](https://sonarcloud.io) checks every push for bugs, code smells and vulnerabilities.                                                                                                                                                                                                                                 |

### Security Analysis

| Check           | Status | What it does                                                                                                                                                                                                               |
| :-------------- | :----- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Push protection | ✅ On  | [GitHub push protection](https://docs.github.com/en/code-security/secret-scanning/push-protection-for-repositories-and-organizations) blocks pushes that contain credentials.                                              |
| Static analysis | ✅ On  | [GitHub CodeQL](https://codeql.github.com) scans GitHub Actions and JavaScript/TypeScript and Rust for security vulnerabilities, using the extended security queries, on every push and pull request to `main` and weekly. |
| Secret scanning | ✅ On  | [GitHub secret scanning](https://docs.github.com/en/code-security/secret-scanning) detects credentials, such as API keys and tokens, committed to the repository.                                                          |

### Dependencies

| Check               | Status | What it does                                                                                                                                                                                                                                                                                                                           |
| :------------------ | :----- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Vulnerability audit | ✅ On  | [npm audit](https://docs.npmjs.com/cli/commands/npm-audit) fails when a shipped dependency has any known vulnerability, or a development dependency has a high or critical one. Part of the [CI workflow](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/actions/workflows/ci.yml) on every push and pull request to `main`. |
| Supply chain risk   | ✅ On  | [Socket.dev](https://socket.dev) flags malicious packages, typosquatting and suspicious behaviour that may not yet have a CVE.                                                                                                                                                                                                         |
| Security alerts     | ✅ On  | [GitHub Dependabot](https://docs.github.com/en/code-security/dependabot) alerts when a dependency has a known vulnerability, using the GitHub Advisory Database.                                                                                                                                                                       |
| Dependency updates  | ❌ Off | [GitHub Dependabot](https://docs.github.com/en/code-security/dependabot) can open pull requests for new and vulnerable dependency versions. Dependencies are updated by hand with `npm run check` instead.                                                                                                                             |

### OpenSSF 🚧

[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/dpuse/dpuse-tool-rust-csv-core-parser/badge)](https://scorecard.dev/viewer/?uri=github.com/dpuse/dpuse-tool-rust-csv-core-parser)

This project is working towards the [OpenSSF Best Practices](https://www.bestpractices.dev) Passing badge, a self-certification covering security policy, vulnerability reporting, build processes, code quality, and more. Currently the [OpenSSF Scorecard](https://scorecard.dev) provides an independent automated assessment of the project's security practices and is an ongoing area of improvement.

### Reporting Vulnerabilities

Please do not open public GitHub issues for security vulnerabilities. Use [GitHub private vulnerability reporting](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/security/advisories/new) instead. See [SECURITY.md](./SECURITY.md) for the full disclosure policy, contact details, and expected response times.

<!-- QUALITY_SECURITY_END -->

<!-- CONTRIBUTING_LICENSE_START -->

## Contributing

This repository is maintained solely by its owner and does not, at present, accept external contributions.

For security vulnerabilities, see [Reporting Vulnerabilities](#reporting-vulnerabilities). For bugs, inconsistencies, or other feedback, [open a GitHub issue](https://github.com/dpuse/dpuse-tool-rust-csv-core-parser/issues) — feedback is read, but responses and fixes are at the maintainer's discretion.

## License

This project is licensed under the MIT License, permitting free use, modification, and distribution.

[MIT](./LICENSE) © 2026 Jonathan Terrell

<!-- CONTRIBUTING_LICENSE_END -->
