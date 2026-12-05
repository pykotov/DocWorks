# AGENTS.md

This is **DocWorks** — a local HTTP document-processing service (JPG/PNG/BMP/PDF/DOCX)
written in Rust (axum, pdfium, local OCR via rusto/PP-OCRv6 — rec — + PP-OCRv5 — det, .docx via zip+quick-xml).
The whole pipeline runs offline; no external LLMs.
Run instructions (console / service / Docker) and configuration — `installation_en.md` / `installation_ru.md`;
a ready-made Windows launcher with default settings — `start.bat`.

## If you are writing a code client for the service

- **Base URL**: `http://localhost:12549` (env var `DOCWORKS_PORT`).
  Check `GET /health` before doing anything.
- **Sources of API truth** (the truth is in these, not in guesses):
  - `openapi.json` — the machine-readable OpenAPI 3.1 specification
    (use it to generate/validate clients);
  - `README.md` — the description with curl examples and the error-code table;
  - `GET /` — the live JSON endpoint index (handy at runtime).
- **All data endpoints are `POST` + a JSON body**
  (`Content-Type: application/json`).
- **Input — exactly one of**:
  - `file` — a path to a file **on the server** (relative to `DOCWORKS_FILE_ROOT`);
  - `data` — the file's base64 bytes.
  - For `POST /images/to-pdf`: `files` (comma-separated paths) or `data`
    (a JSON array of base64).
- **Output**:
  - `output: "data"` (default) — the result bytes in the response body
    (image/PDF) or JSON;
  - `output: "file"` — the result is saved as a temp file **directly under
    `DOCWORKS_FILE_ROOT`** (no `temp/` prefix): `<id>.<ext>` or, with a `temp_id`
    given, `<temp_id>/<id>.<ext>`; the response is JSON `{"name": "..."}`.
    `temp_id` groups files; names are unguessable (16 bytes of CSPRNG →
    32 hex chars); there is **no endpoint listing temp files**.
    Reading — `POST /temp/download`, deleting — `POST /temp/delete` /
    `POST /temp/clean`.
- **`keep_ratio`** (bool, default `true`) on `POST /pdf/to-images` and
  `POST /image/resize`: when **both** `width` and `height` are given, the
  result is fitted inside the `width×height` frame keeping the aspect ratio;
  `false` — exactly `width×height`.
- **Errors — always JSON** `{"error": "message"}` with a 400/404/415/422/500 code.
  The message is always **bilingual**: Russian first, then English, separated
  by ` / ` (e.g. `{"error": "файл не найден / file not found"}`).
  **503** — the OCR pool is busy, a temporary state: retry the request after
  a short pause.
- **Temp-file etiquette**: `output: "file"` files are **not deleted
  automatically**. When you are done, clean up after yourself:
  `POST /temp/clean {"temp_id": "<your id>"}` (a group) or
  `POST /temp/delete {"name": "<name>"}` (one file).
- **Authentication is optional**: if the service is run with `DOCWORKS_API_KEY`,
  all endpoints (except `GET /health`) require the header `X-API-Key: <key>`
  (takes precedence) or `Authorization: Bearer <key>`; otherwise — `401` + JSON
  `{"error": ...}`. The key is handed to the client by the operator
  (env `DOCWORKS_API_KEY`).
  Exception: `GET /` (the index) is public for **local** (loopback) clients
  when the key is **absent**; a wrong key or a network client → `401`.
- **The default bind is `127.0.0.1` only** (without a key). Network access
  without authentication is enabled only by an explicit
  `DOCWORKS_ALLOW_PUBLIC_BIND=1`; with `DOCWORKS_API_KEY` the bind to all
  interfaces is automatic.
- **There is no request-body size limit**: for large files prefer `file`
  (a server-side path) over large base64 in `data`.
- OCR on a multi-page PDF returns the text of all pages concatenated with
  newlines (`\n`) — the `text` field; the `pages` field is the page count.

## If you are modifying the service itself

- Module structure — see `README.md` (the "Structure" section); key files:
  `src/main.rs` (routes/handlers/index), `src/ocr.rs` (the OCR pool),
  `src/pdf.rs`, `src/image.rs`, `src/to_pdf.rs`, `src/markdown.rs`,
  `src/word.rs` (.docx → text/Markdown),
  `src/temp.rs`, `src/error.rs`, `src/files.rs` (path-traversal protection).
- Tests: `cargo test` — fully offline, fixtures in `tests/fixtures/`.
  The rusto runtime does not tolerate parallel init/inference: in the test
  build all its work is serialized by a global `OCR_LOCK` (see `src/ocr.rs`),
  so any `--test-threads` value is safe; in production the pool stays
  parallel.
- Coverage: `cargo llvm-cov --show-missing-lines` — the project goal is
  **100% of lines**; any new code must be accompanied by tests.
  **Documented exception** — the "SCM glue" in `src/main.rs` (all functions
  are marked `#[cfg(windows)]`, reachable only under the Windows Service
  Control Manager / with administrator rights; unit tests do not cover them):
  `service_control_hook`, `my_service_main`, `ffi_service_main`
  (the `define_windows_service!` macro), `run_service`, `run_cli_command`,
  `install_service`, `uninstall_service`, plus **the 2 dispatch lines in
  `main()`** (`return run_cli_command(mode);` and `return run_service();`) —
  they only hand control over to this glue, so they are unreachable from unit
  tests as well. Everything else in the service layer — pure helpers
  (`SERVICE_NAME`, `parse_cli_mode`, `is_service_invocation`,
  `log_file_path`, `init_tracing`, `service_info`, `is_not_installed`,
  `ensure_file_root`) —
  is covered by unit tests. New functions must not extend this exception.
- Windows service (`windows-service = "0.8"`, Windows-only): `main()` run
  modes — `--install` / `--uninstall` (CLI, admin), arg[1] == `DocWorks`
  (SCM launch → `run_service()`), otherwise console mode (`console_run()`).
  The server loop is factored out into `run_from_base(base, is_service)`
  (shared by both modes; the default `DOCWORKS_FILE_ROOT` depends on
  `is_service`: console → `<dir(exe)>/DocWorksTemp`, service →
  `%APPDATA%/DocWorksTemp`).
  In service mode CWD = `System32` → all env paths must be absolute;
  logs — to `logs/docworks.log` next to the exe
  (in service mode also to stderr; in the service's session 0
  stderr is unavailable — only the file remains).
  In console mode tracing events go **only** to the log file; the
  one-shot config dump is printed to stderr separately (`DOCWORKS_LOG_FILE`
  is optional).
  End-to-end check: `service_smoke.ps1` (elevated PowerShell).
- When the API changes, update **all three** sources in sync:
  the JSON index in `src/main.rs` (`root()`), `README.md` and `openapi.json`.
- Validate all new parameters via `ApiError` (`src/error.rs`) — errors must
  come as JSON, not as axum text.

Это **DocWorks** — локальный HTTP-сервис обработки документов (JPG/PNG/BMP/PDF/DOCX)
на Rust (axum, pdfium, локальный OCR rusto/PP-OCRv6 — rec — + PP-OCRv5 — det, .docx через zip+quick-xml).
Весь конвейер работает офлайн, внешних LLM нет.
Инструкции по запуску (консоль / служба / Docker) и настройке — `installation_ru.md` / `installation_en.md`;
готовый Windows-лаунчер с дефолтными настройками — `start.bat`.

## Если пишете код-клиент к сервису

- **Base URL**: `http://localhost:12549` (переменная окружения `DOCWORKS_PORT`).
  Перед началом работы проверьте `GET /health`.
- **Источники описания API** (истина — в них, не в догадках):
  - `openapi.json` — машиночитаемая спецификация OpenAPI 3.1
    (используйте для генерации/проверки клиентов);
  - `README.md` — описание с curl-примерами и таблицей кодов ошибок;
  - `GET /` — живой JSON-индекс эндпоинтов (полезен в рантайме).
- **Все данные-эндпоинты — `POST` + JSON-тело**
  (`Content-Type: application/json`).
- **Вход — ровно один из**:
  - `file` — путь к файлу **на сервере** (относительно `DOCWORKS_FILE_ROOT`);
  - `data` — base64-байты файла.
  - Для `POST /images/to-pdf`: `files` (пути через запятую) или `data`
    (JSON-массив base64).
- **Вывод**:
  - `output: "data"` (по умолчанию) — байты результата в теле ответа
    (изображение/PDF) либо JSON;
  - `output: "file"` — результат сохраняется во **временный файл прямо под
    `DOCWORKS_FILE_ROOT`** (без префикса `temp/`): `<id>.<ext>` или, при указанном
    `temp_id`, `<temp_id>/<id>.<ext>`; ответ — JSON `{"name": "..."}`.
    `temp_id` группирует файлы; имена unguessable (16 байт CSPRNG →
    32 hex-символа); эндпоинта **листинга временных файлов нет**.
    Чтение — `POST /temp/download`, удаление — `POST /temp/delete` /
    `POST /temp/clean`.
- **`keep_ratio`** (bool, по умолчанию `true`) для `POST /pdf/to-images` и
  `POST /image/resize`: при задании **обоих** размеров `width` и `height`
  результат вписывается внутрь рамки `width×height` с сохранением пропорции;
  `false` — точный `width×height`.
- **Ошибки — всегда JSON** `{"error": "сообщение"}` с кодом 400/404/415/422/500.
  Сообщение всегда **двуязычное** — сначала русский, потом английский,
  разделитель ` / ` (пример: `{"error": "файл не найден / file not found"}`).
  **503** — OCR-пул занят, состояние временное: повторите запрос после короткой паузы.
- **Этикет временных файлов**: файлы `output: "file"` **не удаляются сами**.
  После окончания работы обязательно очистите своё:
  `POST /temp/clean {"temp_id": "<ваш id>"}` (группа) или
  `POST /temp/delete {"name": "<имя>"}` (один файл).
- **Аутентификация — опциональная**: если сервис запущен с `DOCWORKS_API_KEY`, все
  эндпоинты (кроме `GET /health`) требуют заголовок `X-API-Key: <ключ>`
  (приоритет) или `Authorization: Bearer <ключ>`; иначе — `401` + JSON
  `{"error": ...}`. Ключ передаётся клиенту оператором (env `DOCWORKS_API_KEY`).
  Исключение: `GET /` (индекс) публичен для **локальных** (loopback) клиентов
  при **отсутствующем** ключе; неверный ключ или клиент из сети → `401`.
- **Bind по умолчанию — только `127.0.0.1`** (без ключа). Сетевой доступ
  без аутентификации включается только явным `DOCWORKS_ALLOW_PUBLIC_BIND=1`;
  с `DOCWORKS_API_KEY` — bind на все интерфейсы автоматически.
- **Лимита на размер тела запроса нет**: для больших файлов предпочитайте
  `file` (путь на сервере) вместо крупных base64 в `data`.
- OCR по многостраничному PDF возвращает текст всех страниц, склеенный
  переводом строки (`\n`) — поле `text`, поле `pages` — количество страниц.

## Если модифицируете сам сервис

- Структура модулей — в `README.md` (раздел «Структура»); ключевое:
  `src/main.rs` (роуты/хендлеры/индекс), `src/ocr.rs` (OCR-пул),
  `src/pdf.rs`, `src/image.rs`, `src/to_pdf.rs`, `src/markdown.rs`,
  `src/word.rs` (.docx → текст/Markdown),
  `src/temp.rs`, `src/error.rs`, `src/files.rs` (защита от path traversal).
- Тесты: `cargo test` — полностью офлайн, фикстуры в `tests/fixtures/`.
  Runtime rusto не терпит параллельной инициализации/инференса: в тестовой
  сборке вся работа с ним сериализована глобальным `OCR_LOCK` (см. `src/ocr.rs`),
  поэтому любой `--test-threads` безопасен; в проде пул остаётся параллельным.
- Покрытие: `cargo llvm-cov --show-missing-lines` — цель проекта **100% строк**;
  любой новый код сопровождать тестами.
  **Задокументированное исключение** — «SCM-клей» в `src/main.rs` (все функции
  помечены `#[cfg(windows)]`, достижимы только из-под Windows Service Control
  Manager / с правами администратора, unit-тест их не покрывает):
  `service_control_hook`, `my_service_main`, `ffi_service_main`
  (макрос `define_windows_service!`), `run_service`, `run_cli_command`,
  `install_service`, `uninstall_service`, плюс **2 строки дистрибуции в
  `main()`** (`return run_cli_command(mode);` и `return run_service();`) —
  они лишь передают управление в этот клей, поэтому тоже недостижимы из
  юнит-тестов. Всё остальное в сервисном слое — чистые хелперы
  (`SERVICE_NAME`, `parse_cli_mode`, `is_service_invocation`,
  `log_file_path`, `init_tracing`, `service_info`, `is_not_installed`,
  `ensure_file_root`) —
  покрыто юнит-тестами. Новые функции не должны расширять это исключение.
- Windows-служба (`windows-service = "0.8"`, Windows-only): режимы запуска
  `main()` — `--install` / `--uninstall` (CLI, admin), аргумент[1] == `DocWorks`
  (запуск SCM → `run_service()`), иначе консольный режим (`console_run()`).
  Серверный цикл вынесен в `run_from_base(base, is_service)` (общий для обоих
  режимов; дефолтный `DOCWORKS_FILE_ROOT` зависит от `is_service`:
  консоль → `<dir(exe)>/DocWorksTemp`, служба → `%APPDATA%/DocWorksTemp`).
  В режиме службы CWD = `System32` → все пути env должны быть абсолютными;
  логи — в `logs/docworks.log` рядом с exe
  (в режиме службы дублируются в stderr; в сессии 0 службы stderr
  недоступен — остаётся только файл).
  В консольном режиме трейсинг-события пишутся **только** в файл лога;
  одноразовый дамп настроек выводится в stderr отдельно
  (`DOCWORKS_LOG_FILE` опционально).
  End-to-end проверка: `service_smoke.ps1` (elevated PowerShell).
- При изменении API синхронно обновлять **все три** источника:
  JSON-индекс в `src/main.rs` (`root()`), `README.md` и `openapi.json`.
- Все новые параметры валидировать через `ApiError` (`src/error.rs`) —
  ошибки должны приходить как JSON, не как текст axum.
