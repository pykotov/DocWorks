# DocWorks

A local HTTP service for document processing: JPG/PNG/BMP, PDF, DOCX.
Rust + axum, local OCR (rusto / PP-OCRv6 rec + PP-OCRv5 det), `.docx` is parsed with zip + quick-xml.
Everything works offline.

> **Russian version** — [`README_ru.md`](README_ru.md).
> Installation and launch — [`installation_en.md`](installation_en.md) (or [`installation_ru.md`](installation_ru.md)).

## How it works

| Input | Result |
|---|---|
| JPG / PNG / BMP image | PDF with that image, a resized image, or its barcodes/QR codes |
| PDF | a single page as an image, all pages as images, OCR text, barcodes/QR codes, page info |
| Markdown text or file | a PDF page |
| DOCX (`.docx`) | text or Markdown |

**Note:** binary `.doc` (Word 97–2003) is **not** supported — please save the
document as `.docx`.

## API

All the data endpoints are `POST` with a JSON body (`Content-Type: application/json`).
Input — exactly **one** of:

- `file` — a path to the file **on the server** (relative to `DOCWORKS_FILE_ROOT`);
- `data` — the file's base64 bytes.

Output — `output: "data"` (the default, the bytes are in the response body)
or `output: "file"` (the result is saved as a temp file; the response — JSON `{"name": "..."}`).

### `GET /` — endpoint index

| Field | Description |
|---|---|
| `name`, `version` | the service name and version |
| `description` | one-line description of the service |
| `endpoints` | list of methods and paths of the data endpoints, with body/response hints |
| `note` | hint: `file`/`data` input, `output: "file"`, no temp-file listing endpoint |

### `POST /pdf/to-image` — PDF page → image

| Parameter | Req. | Description |
|---|---|---|
| `file` / `data` | yes* | a PDF (a path on the server or base64 bytes) |
| `npage` | no | page number, 1-based (default `1`) |
| `width`, `height` | no | target size in pixels. Both given — exactly `width×height` (may distort); only one — the other is scaled proportionally. No default: the page is rendered at its natural size (render scale `DOCWORKS_PDF_RENDER_SCALE`, default `2`) |
| `format` | no | `jpg` (default), `png`, `bmp` |
| `output` | no | `data` (default) or `file` — image to a temp file |
| `temp_id` | no | temp-file group (`output: "file"` only) |

\*exactly one of `file` or `data` is required.

Examples:
- `curl` — see `installation_en.md` (the "Verification" section).

### `POST /pdf/to-images` — all pages → images

| Parameter | Req. | Description |
|---|---|---|
| `file` / `data` | yes* | a PDF |
| `format` | no | `jpg` (default), `png`, `bmp` |
| `width`, `height` | no | target size in pixels; `keep_ratio` applies when both are given. No default: the page is rendered at its natural size (render scale `DOCWORKS_PDF_RENDER_SCALE`, default `2`) |
| `keep_ratio` | no | `true` (default) — if **both** `width` and `height` are given, the page is fitted inside the `width×height` frame keeping the aspect ratio; `false` — exactly `width×height` (may distort) |
| `output` | no | `data` (default) or `file` — images to temp files |
| `temp_id` | no | temp-file group (`output: "file"` only) |

\*exactly one of `file` or `data` is required.
The response (in `data` mode) — a JSON array with one object per page:
`[{"page": 1, "width": W, "height": H, "mime": "image/jpeg", "data": "base64…"}, …]`;
in `output: "file"` mode — `"name"` (the temp file) instead of `"data"`.

### `POST /image/resize` — resize an image

| Parameter | Req. | Description |
|---|---|---|
| `file` / `data` | yes* | a JPG / PNG / BMP |
| `width`, `height` | yes* | target size in pixels — at least one of `width` or `height` is required |
| `format` | no | output format (default — the input format): `jpg`, `png`, `bmp` |
| `quality` | no | JPEG quality 1–100 (only for `jpg` output; default — the codec quality) |
| `keep_ratio` | no | `true` (default) — if **both** `width` and `height` are given, the image is fitted inside the `width×height` frame keeping the aspect ratio; `false` — exactly `width×height` (may distort) |
| `output` | no | `data` (default) or `file` — image to a temp file |
| `temp_id` | no | temp-file group (`output: "file"` only) |

\*exactly one of `file` or `data` is required.
If only one of `width` / `height` is given — the other is scaled proportionally
(`keep_ratio` only takes effect when **both** are given).

### `POST /images/to-pdf` — images → PDF

| Parameter | Req. | Description |
|---|---|---|
| `files` | yes* | comma-separated list of paths (relative to `DOCWORKS_FILE_ROOT`) |
| `data` | yes* | a JSON array of base64 bytes |
| `pagesize` | no | `a4` (default) or `letter` (case-insensitive) |
| `margin` | no | margin in mm (default `10`, range 0–60) |
| `output` | no | `data` (default) or `file` — PDF to a temp file |
| `temp_id` | no | temp-file group (`output: "file"` only) |

\*exactly one of `files` or `data` is required.

### `POST /ocr` — PDF/images → text (local OCR)

| Parameter | Req. | Description |
|---|---|---|
| `file` / `data` | yes* | a PDF **or** an image (`.jpg` / `.png` / `.bmp`) |
| `pages` | no | **PDF only**: comma-separated list of page numbers, 1-based (e.g. `"1,3"`); all pages by default; a single request may not exceed `DOCWORKS_MAX_PAGES` (default `30`) |

\*exactly one of `file` or `data` is required.
The response — JSON `{"text": "…", "pages": N, "duration_ms": M}`;
for a multi-page PDF the text of the pages is concatenated with newlines
(`\n`) in page order.
The engine (PP-OCRv6 recognition + PP-OCRv5 detection, via rusto) works fully
offline: it loads local model files (`det.rten`, `rec.mnn`, `dict.txt`) from
`DOCWORKS_OCR_MODELS_DIR` (default `models/` next to the exe) —
there is **no network access and no auto-download**; if a model file is
missing — 500.
`503` — the OCR pool is busy: a temporary state, retry the request after
a short pause.

**GPU acceleration is optional and off by default.** Build with
`cargo build --features gpu` to link the NVIDIA CUDA backend (`rusto-nn-cuda`),
which offloads the recognition engine's GEMM kernels to the GPU (the
convolutions stay on CPU — the gain is therefore modest, not a full offload).
The accelerator is driver-gated and graceful: when no NVIDIA driver is
present the service logs a warning at startup and transparently runs every
step on CPU, and recognition results are identical either way. The default
build does not link CUDA at all.

### `POST /barcode/read` — image/PDF → barcodes & QR codes (offline)

| Parameter | Req. | Description |
|---|---|---|
| `file` / `data` | yes* | an image (`.jpg` / `.png` / `.bmp`) **or** a PDF |
| `pages` | no | **PDF only**: comma-separated list of page numbers, 1-based (e.g. `"1,3"`); all pages by default; a single request may not exceed `DOCWORKS_MAX_PAGES` (default `30`) |
| `formats` | no | comma-separated symbologies to decode (e.g. `"qr,code128,ean13"`); **all supported** when absent. Tokens are case-insensitive and tolerate dashes (`EAN-13`), see the list below |

\*exactly one of `file` or `data` is required.

The response — JSON:

```json
{
  "barcodes": [
    { "type": "qr", "value": "https://…", "page": 1, "bbox": { "x": 12, "y": 34, "w": 200, "h": 198 } }
  ],
  "pages": 2,
  "duration_ms": 41
}
```

- `barcodes[]` — the decoded symbols in scan order (empty list if none are found);
- `type` — the symbology: `ean8`, `ean13`, `upca`, `upce`, `isbn10`, `isbn13`, `itf`, `databar`, `databar_expanded`, `codabar`, `code39`, `code93`, `code128`, `qr`, `sq`;
- `value` — the decoded payload;
- `page` — the 1-based page (or 1 for a single image) where the code was found;
- `bbox` — the symbol's pixel bounding box (`x`, `y`, `w`, `h`), **omitted** when the decoder did not report a position;
- `pages` — the number of images/PDF pages actually scanned;
- `duration_ms` — the total scan time in milliseconds.

**Supported format tokens** (the `formats` value): `ean8, ean13, upca, upce,
isbn10, isbn13, itf` (alias `i25`), `databar`, `databar_expanded`, `codabar`,
`code39`, `code93`, `code128`, `qr` (alias `qrcode`), `sq` (alias `sqcode`).
An unknown token → `400` naming the token and listing the allowed ones.
`databar_expanded` and the EAN-variant labels (`upca`, `upce`, `isbn10`,
`isbn13`) are opt-in on top of their base decoder.

The backend is **zedbar** — a pure-Rust decoder: fully offline, **no C
toolchain at build time and no native runtime library**, and the same build
runs everywhere (including the slim Docker image). There is **no**
`output: "file"` mode (the result is always JSON, like `/ocr`) and no
confidence/`quality` metric.

### `POST /markdown/to-pdf` — Markdown → PDF

| Parameter | Req. | Description |
|---|---|---|
| `text` | yes* | markdown text (in JSON — with `\n` escaping) |
| `file` | yes* | a `.md` markdown file (relative to `DOCWORKS_FILE_ROOT`) |
| `pagesize` | no | `a4` (default) or `letter` |
| `margin` | no | margin in mm (default `10`, range 0–60) |
| `output` | no | `data` (default) or `file` — PDF as a temp file |
| `temp_id` | no | temp-file group (`output: "file"` only) |

\*exactly one of `text` or `file` is required (if both are present, `text` is used).

### `POST /docx/to-text` — .docx → plain text

| Parameter | Req. | Description |
|---|---|---|
| `file` / `data` | yes* | a `.docx` file (a path on the server or base64 bytes) |
| `output` | no | `data` (default) or `file` — the text to a temp file |
| `temp_id` | no | temp-file group (`output: "file"` only) |

\*exactly one of `file` or `data` is required.
The response — the document text (Content-Type `text/plain; charset=utf-8`);
in `output: "file"` mode — JSON `{"name": "…"}`.
Binary `.doc` (Word 97–2003) is **not** supported (415).

### `POST /docx/to-markdown` — .docx → Markdown

| Parameter | Req. | Description |
|---|---|---|
| `file` / `data` | yes* | a `.docx` file (a path on the server or base64 bytes) |
| `output` | no | `data` (default) or `file` — the Markdown to a temp file |
| `temp_id` | no | temp-file group (`output: "file"` only) |

\*exactly one of `file` or `data` is required.
The response — the document Markdown (Content-Type `text/markdown; charset=utf-8`);
in `output: "file"` mode — JSON `{"name": "…"}`.
Binary `.doc` (Word 97–2003) is **not** supported (415).

### PDF info — `POST /pdf/info`

| Parameter | Req. | Description |
|---|---|---|
| `file` / `data` | yes* | a PDF |

\*exactly one of `file` or `data` is required.
The response — JSON:
`{"pages": N, "file_size": B, "pdf_version": "…", "width": W, "height": H,
"orientation": "…", "paper_size": "…", "metadata": {…}}`
(`width`/`height` — the first page, in points; `metadata` — an object of
the document's metadata fields; `400` if the PDF has no pages).

## Temp files (`output: "file"`)

Result files with `output: "file"` are saved **directly under `DOCWORKS_FILE_ROOT`**:
`<id>.<ext>` or, when a `temp_id` is given, `<temp_id>/<id>.<ext>`.
`temp_id` groups files (all files of one task in one folder).
Names are unguessable: 16 bytes of CSPRNG → 32 hex characters.

There is **no endpoint listing temp files** — the client knows the names
they received in the `{"name": "…"}` response.

| Endpoint | Body | What it does |
|---|---|---|
| `POST /temp/upload` | `{"data": "base64", "temp_id"?: "…"}` | save client bytes (PDF or image) to a temp file → `{"name": "…"}` |
| `POST /temp/download` | `{"name": "…"}` | download the file (bytes in the response) |
| `POST /temp/delete` | `{"name": "…"}` | delete one file |
| `POST /temp/clean` | `{"temp_id": "…"}` | delete the whole group |

Files are **not deleted automatically** — the client cleans up after itself
when it is done.

## Error codes

| Code | When | Example |
|---|---|---|
| 400 | an unknown `output` value / malformed body | `{"error": "неизвестное значение 'output' 'x' (допустимы 'data' или 'file') / unknown 'output' value 'x' (use 'data' or 'file')"}` |
| 401 | wrong or missing API key | `{"error": "неверный API-ключ / invalid API key"}` |
| 404 | the file is not found / escaping `DOCWORKS_FILE_ROOT` | `{"error": "файл «notes.txt» не найден / file 'notes.txt' not found"}` |
| 415 | unsupported input type (e.g. binary `.doc`) | `{"error": "data должно быть файлом .docx (ожидается заголовок ZIP); бинарные .doc (Word 97-2003) не поддерживаются — сохраните документ как .docx / data must be a .docx file (ZIP header expected); binary .doc (Word 97-2003) is not supported — save the document as .docx"}` |
| 422 | wrong type / missing field in the JSON body | `{"error": "invalid type: string \"abc\", expected u32"}` |
| 500 | internal error | `{"error": "…"}` |
| 503 | the OCR pool is busy (all engines are occupied) — retry after a short pause | `{"error": "пул OCR исчерпан (все движки заняты) / OCR pool exhausted (all engines busy)"}` |

The messages are **bilingual**: Russian first, then English, separated by ` / `.

Response examples:
- `404`: `{"error": "файл «notes.txt» не найден / file 'notes.txt' not found"}`
- `415` (.docx): `{"error": "data должно быть файлом .docx (ожидается заголовок ZIP); бинарные .doc (Word 97-2003) не поддерживаются — сохраните документ как .docx / data must be a .docx file (ZIP header expected); binary .doc (Word 97-2003) is not supported — save the document as .docx"}`
- `503` (OCR pool): `{"error": "пул OCR исчерпан (все движки заняты) / OCR pool exhausted (all engines busy)"}`

## How to run

**Console (no admin rights needed):**

```bat
set DOCWORKS_PORT=12549
set DOCWORKS_FILE_ROOT=C:\Docs\incoming
target\release\docworks.exe
```

**Windows service (admin rights required):**

```bat
target\release\docworks.exe --install
sc.exe start DocWorks
:: stop:  sc.exe stop DocWorks
:: uninstall: target\release\docworks.exe --uninstall
```

Full instructions for running (console / service / Docker) and parameter
configuration — [`installation_en.md`](installation_en.md).

## Web UI

A small built-in page (`GET /ui`, served as `index.html`) — a ready-made
demo for the main endpoints (PDF → image, OCR, barcodes/QR, .docx →
text/Markdown, images → PDF). The page is embedded into the binary via
`include_str!`
(from `web/index.html`).

## Structure

```
DocWorks/
├── src/
│   ├── main.rs        # routes, handlers, JSON index (root()), config, logging
│   ├── config.rs      # Config (env vars)
│   ├── error.rs       # ApiError → JSON {"error": "…"}
│   ├── files.rs       # input sources: file path (path-traversal protection) / base64 data
│   ├── pdf.rs         # PDF rendering (pdfium), PDF info
│   ├── to_pdf.rs      # image → PDF, images → PDF (lopdf)
│   ├── image.rs       # resize, formats (image crate)
│   ├── markdown.rs    # Markdown → PDF (pulldown-cmark + lopdf + fonts)
│   ├── word.rs        # .docx → text / Markdown (zip + quick-xml)
│   ├── ocr.rs         # OCR pool (rusto / PP-OCRv6 rec + PP-OCRv5 det)
│   ├── barcode.rs     # barcode/QR decode (zedbar — pure Rust)
│   ├── temp.rs        # temp files: names, temp/upload|download|delete|clean
│   └── index.rs       # the embedded web UI (web/index.html)
├── tests/             # offline integration tests + fixtures
│   └── fixtures/      # sample_invoice.pdf, custom_size.pdf, blank.png
├── web/index.html     # the source of the embedded Web UI
├── README.md          # API (EN) — this file
├── README_ru.md       # API (RU)
├── installation_en.md # running and configuration (EN)
├── installation_ru.md # running and configuration (RU)
├── openapi.json       # OpenAPI 3.1
├── start.bat          # Windows launcher
├── Dockerfile
├── .env.example
└── service_smoke.ps1  # end-to-end check of the Windows service
```
