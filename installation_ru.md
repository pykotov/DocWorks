# DocWorks — установка и запуск

> **Англоязычная версия** — [`installation_en.md`](installation_en.md).
> Описание API, коды ошибок, примеры curl — [`README_ru.md`](README_ru.md) (или [`README.md`](README.md)).

## Быстрый старт (Windows, одна команда)

`start.bat` — готовый лаунчер с дефолтными настройками:

- **Release-сборка** (первый запуск, несколько минут — компилируются
  зависимости Rust + модели OCR):

  ```bat
  start.bat
  ```

  Первый запуск — единственный долгий; дальше лаунчер стартует мгновенно.

- Если служба уже установлена — лаунчер просто стартует её.

## Docker

`Dockerfile` в репозитории — multi-stage сборка (build → runtime,
нужен glibc ≥ 2.35 — alpine:3.20+, debian:bookworm, ubuntu:24.04).

```bash
docker build -t docworks .
docker run -d --name docworks \
  -p 12549:12549 \
  -v C:\Docs\incoming:/data \
  docworks
# Внутри контейнера FILE_ROOT=/data (переопределить: -e DOCWORKS_FILE_ROOT=/ваш/путь)
```

- Bind: внутри контейнера автоматически `0.0.0.0`
  (это нужно для проброса портов Docker).
- Health: `curl http://localhost:12549/health`
- Логи: `docker logs -f docworks`

## Ручная установка (Windows)

### Консольный режим (без администратора)

```bat
set DOCWORKS_PORT=12549
set DOCWORKS_FILE_ROOT=C:\Docs\incoming
set DOCWORKS_FONTS_DIR=C:\Fonts
set DOCWORKS_OCR_POOL_SIZE=4
set DOCWORKS_MAX_PAGES=30
set DOCWORKS_PDF_RENDER_SCALE=2.0
:: DOCWORKS_API_KEY=секрет-123
:: DOCWORKS_ALLOW_PUBLIC_BIND=1
target\release\docworks.exe
```

По умолчанию `DOCWORKS_FILE_ROOT` (если переменная не задана): `<dir(exe)>/DocWorksTemp` —
рядом с тем же `docworks.exe`, в подпапке `DocWorksTemp`.
Каталог создаётся автоматически, если его нет.

### Служба Windows (нужен администратор)

```bat
:: 1. установка (из admin-cmd):
target\release\docworks.exe --install
:: 2. переменные для службы (машинный scope):
setx /M DOCWORKS_PORT 12549
setx /M DOCWORKS_FILE_ROOT C:\Docs\incoming
setx /M DOCWORKS_FONTS_DIR C:\Fonts
setx /M DOCWORKS_OCR_POOL_SIZE 4
setx /M DOCWORKS_MAX_PAGES 30
setx /M DOCWORKS_PDF_RENDER_SCALE 2.0
setx /M DOCWORKS_LOG_FILE C:\Docs\docworks-service.log
:: setx /M DOCWORKS_API_KEY секрет-123
:: 3. старт/стоп (из admin-cmd):
sc.exe start DocWorks
sc.exe stop  DocWorks
:: 4. деинсталляция:
target\release\docworks.exe --uninstall
```

Лог — `logs/docworks.log` рядом с исполняемым файлом
(или `DOCWORKS_LOG_FILE`). В режиме службы события дублируются в stderr
(в сессии 0 службы stderr недоступен — остаётся только файл).
В консольном режиме трейсинг-события пишутся **только** в файл лога;
одноразовый дамп настроек выводится в терминал отдельно.
В режиме службы рабочая папка — `System32`, поэтому все пути из
переменных окружения должны быть **абсолютными**.

По умолчанию `DOCWORKS_FILE_ROOT` в режиме службы: `%APPDATA%/DocWorksTemp`.

## GPU-ускорение (опционально, NVIDIA RTX 4090 и аналоги)

По умолчанию бинарник собирается **без** CUDA — весь OCR работает на CPU,
драйвер NVIDIA не требуется. `start.bat` раздаёт именно эту сборку.

Чтобы включить GPU-ускорение, соберите из исходников с фичей `gpu`:

```bat
cargo build --release --features gpu
```

- Ускоряется только стадия **распознавания** (PP-OCRv6, MNN):
  матричное умножение (GEMM) уходит на GPU; детекция (PP-OCRv5, RTen)
  и остальные операции MNN остаются на CPU.
- Нужен **драйвер** NVIDIA (загружается динамически при старте,
  CUDA toolkit не требуется). Если драйвера нет — сервис стартует
  штатно, пишет предупреждение
  (`CUDA driver unavailable, recognition runs on CPU`) и работает
  на чистом CPU.
- Фактически используемый бэкенд сообщается при старте
  (`ocr_backend = ...`) и в `GET /health` — поле `ocr_backend`:
  `"GPU"`, когда зарегистрирован CUDA-бэкенд, иначе `"CPU"`.
  Версия сервиса — в том же ответе (`version`).

## Переменные окружения

| Переменная | По умолчанию | Описание |
|---|---|---|
| `DOCWORKS_PORT` | `12549` | TCP-порт |
| `DOCWORKS_FILE_ROOT` | `<dir(exe)>/DocWorksTemp` (консоль), `%APPDATA%/DocWorksTemp` (служба) | каталог, где ищутся файлы из запросов (и создаются временные файлы) |
| `DOCWORKS_FONTS_DIR` | `fonts` (относительно каталога exe) | TTF-шрифты для PDF (fallback-набор встроен) |
| `DOCWORKS_OCR_MODELS_DIR` | `models` (относительно каталога exe) | откуда загружаются локальные файлы моделей OCR (`det.rten` — детекция PP-OCRv5 mobile, `rec.mnn` — распознавание PP-OCRv6 medium (кириллица), `dict.txt`; авто-загрузки нет) |
| `DOCWORKS_OCR_POOL_SIZE` | `4` | сколько параллельных OCR-движков |
| `DOCWORKS_MAX_PAGES` | `30` | максимум страниц на запрос |
| `DOCWORKS_PDF_RENDER_SCALE` | `2.0` | масштаб рендера (DPI = 72 × scale) |
| `DOCWORKS_API_KEY` | — (выкл) | API-ключ: все эндпоинты, кроме `GET /health`, требуют `X-API-Key: <key>` (или `Authorization: Bearer <key>`); при ключе сервер автоматически слушает все интерфейсы |
| `DOCWORKS_ALLOW_PUBLIC_BIND` | — (выкл) | без API-ключа `1` разрешает bind на `0.0.0.0`; по умолчанию — только `127.0.0.1` (loopback) |

Примечание: bind по умолчанию — `127.0.0.1` (только сама машина).
Сетевым клиентам сервис обслуживает **только** при заданном
`DOCWORKS_API_KEY` (или явном `DOCWORKS_ALLOW_PUBLIC_BIND=1` для LAN).

## Проверка

```bat
curl.exe -s -m 5 http://127.0.0.1:12549/health
:: {"status":"ok","service":"docworks","version":"0.1.0","ocr_backend":"CPU","ocr_pool_size":4,"max_pages":30}

:: PDF → картинка (base64 в теле ответа):
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"sample_invoice.pdf\",\"npage\":1,\"width\":1200,\"height\":1600}" ^
  http://127.0.0.1:12549/pdf/to-image -o out.png

:: PDF → текст (OCR):
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"sample.pdf\"}" ^
  http://127.0.0.1:12549/ocr

:: изображение/PDF → штрихкоды и QR (офлайн):
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"label.png\",\"formats\":\"qr,code128,ean13\"}" ^
  http://127.0.0.1:12549/barcode/read

:: PDF info:
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"sample.pdf\"}" ^
  http://127.0.0.1:12549/pdf/info

:: .docx → текст:
curl.exe -X POST -H "Content-Type: application/json" ^
  -d "{\"file\":\"report.docx\"}" ^
  http://127.0.0.1:12549/docx/to-text
```

Все остальные примеры — в [`README_ru.md`](README_ru.md) (curl-примеры по каждому эндпоинту).
