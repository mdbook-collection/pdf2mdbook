# pdf2mdbook

Convert PDF books (including scanned books) into clean, nested [mdBook](https://rust-lang.github.io/mdBook/) projects using a **Rust core + Flutter desktop UI**, with zero Python or PyTorch runtime dependencies.

## Architecture

```text
pdf2mdbook/
├── Cargo.toml
├── crates/
│   ├── pdf2mdbook-core/    # Core library: PDFium render, Surya VLM client, llama-server lifecycle,
│   │                       # DeepSeek/OpenAI heading polish, HTML->MD (MathJax/tables/images),
│   │                       # embedded mdbook-driver HTML builder, hardware probe, model downloader
│   ├── pdf2mdbook-cli/     # Standalone CLI binary (`pdf2mdbook`)
│   └── pdf2mdbook-ffi/     # flutter_rust_bridge v2 bindings (`pdf2mdbook_ffi`)
└── apps/
    └── flutter_app/        # Flutter Desktop UI (Windows)
```

## Runtime Requirements

1. **`llama-server`** (`llama.cpp` with Vulkan / Metal / CUDA / CPU support):
   ```powershell
   winget install -e --id ggml.llamacpp
   ```
2. **`pdfium.dll`** matching `pdfium-render` (`chromium/8179`):
   Place `pdfium.dll` next to the executable (or under `third_party/pdfium/bin/`, or set `PDFIUM_PATH`).
3. **Surya 2.5 GGUF models** (downloaded automatically on first run, or reused from `%USERPROFILE%\.cache\huggingface\hub`):
   - `datalab-to/surya-ocr-2.5-gguf`: `surya-2.5.gguf` (or `surya-2.5-Q8_0.gguf`) + `surya-2.5-mmproj.gguf`
4. **Optional LLM heading-level polish** (OpenAI-compatible endpoint such as DeepSeek `deepseek-flash`):
   Copy `.env.example` to `.env` and fill in `OPENAI_API_KEY`, `OPENAI_BASE_URL`, `OPENAI_MODEL`.

## Build

```powershell
# Rust CLI + FFI library
cargo build --release -p pdf2mdbook-cli -p pdf2mdbook-ffi
Copy-Item third_party\pdfium\bin\pdfium.dll target\release\pdfium.dll -Force

# Flutter Windows desktop app (bundles pdf2mdbook_ffi.dll and pdfium.dll)
cd apps\flutter_app
flutter build windows --release
```

Output bundle: `apps\flutter_app\build\windows\x64\runner\Release\` (~50 MB total, including embedded `mdbook-driver`).

## CLI Usage

```powershell
# Detect GPU / VRAM and recommended parallel & ctx-size settings
pdf2mdbook probe

# End-to-end PDF -> Surya VLM -> optional LLM polish -> mdBook (+ HTML)
pdf2mdbook build input.pdf -o output --depth 2 --parallel 6 --use-llm --build-html

# Attach to an already-running llama-server
pdf2mdbook build input.pdf -o output --llama-url http://127.0.0.1:8080 --page-range 0-9 --build-html

# Convert existing Marker-compatible chunks JSON directory
pdf2mdbook convert extracted/book -o output --depth 2 --build-html

# Standalone LLM heading-level polish on an existing chunks JSON file
pdf2mdbook polish extracted/book/book.json --timeout 300

# Build HTML from an existing mdBook directory
pdf2mdbook html output --dest-dir output/book
```

## Notes

- Per-page OCR results are cached in `<work_dir>/<stem>/pages_cache/page_XXXX.json` so interrupted jobs resume automatically.
- `llm_polish` sends UTF-8 JSON directly (no `\uXXXX` escaping bloat) with a 300s default timeout.
- On Windows, spawned `llama-server` processes are bound to a Job Object so closing the app never leaves orphaned GPU processes.
- To regenerate Flutter Rust Bridge bindings after editing `crates/pdf2mdbook-ffi/src/api.rs`:
  ```powershell
  cd apps\flutter_app
  flutter_rust_bridge_codegen generate
  ```
