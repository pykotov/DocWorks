# DocWorks — installation and launch

> **Russian version** — [`installation_ru.md`](installation_ru.md).
> API description, error codes, curl examples — [`README.md`](README.md) (or [`README_ru.md`](README_ru.md)).

## Quick start (Windows, one command)

`start.bat` — a ready-made launcher with default settings:

- **Release build** (first run, a few minutes — the Rust + OCR model
  dependencies compile):

  ```bat
  start.bat
  ```

  The first run is the only slow one; from then on the launcher starts
  instantly.

- If the service is already installed, the launcher just starts it.

## Docker

`Dockerfile` in the repository — multi-stage build (build → runtime,
glibc ≥ 2.35 required — alpine:3.20+, debian:bookworm, ubuntu:24.04).

```bash
docker build -t docworks .
docker run -d --name docworks \
  -p 12549:12549 \
  -v C:\Docs\incoming:/data \
  docworks
# Inside the container FILE_ROOT=/data (override with -e DOCWORKS_FILE_ROOT=/your/path)
```

- Bind: inside the container it's `0.0.0.0` automatically
  (Docker's port mapping needs it).
- Health: `curl http://localhost:12549/health`
- Logs: `docker logs -f docworks`

## Manual install (Windows)

### Console mode (no admin rights needed)

```bat
set DOCWORKS_PORT=12549
set DOCWORKS_FILE_ROOT=C:\Docs\incoming
set DOCWORKS_FONTS_DIR=C:\Fonts
set DOCWORKS_OCR_POOL_SIZE=4
set DOCWORKS_MAX_PAGES=30
set DOCWORKS_PDF_RENDER_SCALE=2.0
:: DOCWORKS_API_KEY=secret-123
:: DOCWORKS_ALLOW_PUBLIC_BIND=1
target\release\docworks.exe
```

Default `DOCWORKS_FILE_ROOT` (if the variable is not set): `<dir(exe)>/DocWorksTemp` —
the same `docworks.exe` location + a `DocWorksTemp` subfolder.
If the folder does not exist, it is created automatically.

### Windows service (admin rights required)

```bat
:: 1. install (from an elevated cmd):
target\release\docworks.exe --install
:: 2. set variables for the service (machine scope):
setx /M DOCWORKS_PORT 12549
setx /M DOCWORKS_FILE_ROOT C:\Docs\incoming
setx /M DOCWORKS_FONTS_DIR C:\Fonts
setx /M DOCWORKS_OCR_POOL_SIZE 4
setx /M DOCWORKS_MAX_PAGES 30
setx /M DOCWORKS_PDF_RENDER_SCALE 2.0
setx /M DOCWORKS_LOG_FILE C:\Docs\docworks-service.log
:: setx /M DOCWORKS_API_KEY secret-123
:: 3. start/stop (from an elevated cmd):
sc.exe start DocWorks
sc.exe stop  DocWorks
:: 4. uninstall:
target\release\docworks.exe --uninstall
```

The service logs to `logs/docworks.log` next to the executable (or to
`DOCWORKS_LOG_FILE`). In service mode events are also mirrored to stderr
(in the service's session 0 this is unavailable — only the file remains).
In console mode tracing events go **only** to the log file; the one-shot
config dump is printed to the terminal separately.
In service mode the working directory is `System32`, so all paths from
environment variables must be **absolute**.

The default `DOCWORKS_FILE_ROOT` in service mode: `%APPDATA%/DocWorksTemp`.

## GPU acceleration (optional, NVIDIA RTX 4090 and similar)

By default the binary is built **without** CUDA — all OCR runs on the CPU,
no NVIDIA driver is needed. `start.bat` ships exactly this build.

To enable GPU acceleration, build from source with the `gpu` feature:

```bat
cargo build --release --features gpu
```

- Only the **recognition** stage (PP-OCRv6, MNN) is accelerated: matrix
  multiplication (GEMM) moves to the GPU; detection (PP-OCRv5, RTen) and
  the remaining MNN ops stay on the CPU.
- The NVIDIA **driver** is required (it is loaded dynamically at startup,
  the CUDA toolkit is not). If the driver is absent, the service starts
  normally and logs a warning
  (`CUDA driver unavailable, recognition runs on CPU`), falling back to
  pure-CPU inference.
- The backend actually in use is reported at startup (`ocr_backend = ...`)
  and in `GET /health` — field `ocr_backend`: `"GPU"` when the CUDA
  backend is registered, `"CPU"` otherwise. The service version is in the
  same response (`version`).

## Environment variables

| Variable | Default | Description |
|---|---|---|
| `DOCWORKS_PORT` | `12549` | the TCP port |
| `DOCWORKS_FILE_ROOT` | `<dir(exe)>/DocWorksTemp` (console), `%APPDATA%/DocWorksTemp` (service) | the directory where files in requests are looked up (and where temp files are created) |
| `DOCWORKS_FONTS_DIR` | `fonts` (relative to the exe directory) | TTF fonts for PDF (the fallback set is embedded) |
| `DOCWORKS_OCR_MODELS_DIR` | `models` (relative to the exe directory) | where the local OCR model files are loaded from (`det.rten` — PP-OCRv5 mobile detection, `rec.mnn` — PP-OCRv6 medium recognition (Cyrillic), `dict.txt`; no auto-download) |
| `DOCWORKS_OCR_POOL_SIZE` | `4` | the number of parallel OCR engines |
| `DOCWORKS_MAX_PAGES` | `30` | max number of pages per request |
| `DOCWORKS_PDF_RENDER_SCALE` | `2.0` | rendering scale (DPI = 72 × scale) |
| `DOCWORKS_API_KEY` | — (off) | an API key: all endpoints except `GET /health` require `X-API-Key: <key>` (or `Authorization: Bearer <key>`); with a key, the server automatically binds to all interfaces |
| `DOCWORKS_ALLOW_PUBLIC_BIND` | — (off) | without an API key, `1` enables binding to `0.0.0.0`; default — only `127.0.0.1` (loopback) |

Note: the default bind is `127.0.0.1` (only the machine itself).
Network clients are served **only** when `DOCWORKS_API_KEY` is set,
or when `DOCWORKS_ALLOW_PUBLIC_BIND=1` is explicitly set (for a LAN).

## Verification

```bat
curl.exe -s -m 5 http://127.0.0.1:12549/health
:: {"status":"ok","service":"docworks","version":"0.1.0","ocr_backend":"CPU","ocr_pool_size":4,"max_pages":30}

:: PDF → image (base64 in the response body):
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"sample_invoice.pdf\",\"npage\":1,\"width\":1200,\"height\":1600}" ^
  http://127.0.0.1:12549/pdf/to-image -o out.png

:: PDF → text (OCR):
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"sample.pdf\"}" ^
  http://127.0.0.1:12549/ocr

:: image/PDF → barcodes & QR codes (offline):
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"label.png\",\"formats\":\"qr,code128,ean13\"}" ^
  http://127.0.0.1:12549/barcode/read

:: PDF info:
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"sample.pdf\"}" ^
  http://127.0.0.1:12549/pdf/info

:: .docx → text:
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"report.docx\"}" ^
  http://127.0.0.1:12549/docx/to-text
```

All the other examples — in [`README.md`](README.md) (curl examples per endpoint).
