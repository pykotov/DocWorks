# План: распознавание штрихкодов — `POST /barcode/read` ✅

Согласовано с пользователем 2026-12-04. **Готово и реализовано** (см. отметки `[x]`).
Стековое решение: декодер — **zedbar 0.7.0** (чистый Rust, офлайн, **без C-тулчейна
при сборке и без нативной рантайм-библиотеки**); `zbar-src` удалён из `Cargo.toml`.
`zbar-src 0.1.5`, `to_luma8` и метрика `quality` — **отказались** (в zedbar поле
`Symbol.quality` объявлено `pub(crate)`, недоступно извне).

## 1. Спецификация эндпоинта

**Вход** (POST, JSON; ровно один из `file`/`data`):

| Параметр | Обяз. | Описание |
|---|---|---|
| `file` / `data` | да* | изображение `.jpg/.png/.bmp` **или** PDF (путь на сервере / base64) |
| `pages` | нет | **только PDF**: номера страниц через запятую, с 1; по умолчанию все, максимум `DOCWORKS_MAX_PAGES` (30) |
| `formats` | нет | через запятую, токены (см. ниже): `ean8, ean13, upca, upce, isbn10, isbn13, itf (i25), databar, databar_expanded, codabar, code39, code93, code128, qr (qrcode), sq (sqcode)`; не задан — все; неизвестный токен → 400 со списком допустимых. `PDF417` **нет** (отсутствует в zedbar). |

**Ответ 200** (плоский список, поле `page`):

```json
{
  "barcodes": [
    {"type": "qr", "value": "https://…", "page": 1, "bbox": {"x":12,"y":34,"w":200,"h":198}}
  ],
  "pages": 2,
  "duration_ms": 41
}
```

- `type` — токен символа: `ean8/ean13/upca/upce/isbn10/isbn13/itf/databar/databar_expanded/codabar/code39/code93/code128/qr/sq`;
- `value` — расшифрованные данные кода;
- `bbox` — опционально (нет, если декодер не сообщил позицию);
- `pages` — количество страниц/изображений, по которым выполнялось сканирование;
- `duration_ms` — общее время сканирования, мс.
- **Метрики `quality`/уверенности нет** (недоступна в zedbar 0.7.0).

**Ошибки** — JSON, двуязычные `ru / en`: 400 (нет входа, неверные `pages`/`formats`,
не PDF/изображение), 404, 415, 500.
**Режима `output: "file"` нет** — результат JSON, как у `/ocr`.

## 2. Реализация (`src/main.rs`) — [x]

1. Хендлер `barcode_read` по образцу `ocr_handler`: `resolve_input`, тип входа
   (`%PDF` → PDF, иначе `image_kind_from_bytes`), PDF: `pdf::load_document` →
   `parse_pages` → `pdf::pdf_to_images`; изображение: `image::decode`;
   на страницу RGBA → `barcode::scan_image`; `formats` → `barcode::parse_formats`;
   ответ: `barcodes` (+`page`), `pages`, `duration_ms`.
2. Маршрут: `.route("/barcode/read", post(barcode_read))`.
3. JSON-индекс `root()`: запись `POST /barcode/read` ("zedbar — pure Rust").

## 3. Тесты (100% покрытия строк) — [x]

- Модульные в `barcode.rs` — **9 шт.**.
- Интеграционные в тестовом модуле `main.rs` (паттерн `post_json`):
  `barcode_read_decodes_fixtures`, `barcode_read_pdf_reports_page`,
  `barcode_read_format_filter_and_data_input`, `barcode_read_error_matrix`;
  + `/barcode/read` в списке защищаемых путей (тесты `app_with_key`).
- **Результат: 290 passed / 0 failed** (14 тестов по баркодам).

## 4. Документация (три источника синхронно) — [x]

1. `README.md` — секция `### POST /barcode/read` + строка в «How it works»;
2. `README_ru.md` — зеркало (секция + таблица + структура + web UI);
3. `openapi.json` — path `/barcode/read` + схемы `BarcodeReadRequest`, `Barcode`,
   `BarcodeReadResponse` (+ тег `barcode`); валиден (JSON-парсинг OK);
4. `installation_en.md` / `installation_ru.md` — curl-пример.

## 5. Web-UI (вкладка «Штрихкоды» / "Barcodes") — [x]

- `web/index.html`: вкладка + секция: файл, `pages`, `formats`, кнопка,
  таблица кодов (стр. / тип / значение / границы), «Копировать» / «Скачать .txt»;
- `web/app.js`: i18n (ru+en), `bindBarcode()`, POST `/barcode/read`, рендер, ошибки;
- `web/style.css` — общие стили `table`/`th`/`td` уже применяются к `#bc-table`.

## 6. Сборка и окружение — [x]

- **zedbar** — чистый Rust: C-компилятор при сборке **не нужен**, рантайм-зависимостей
  нет; slim-образ Docker работает «как есть». Docker-степ `build-essential` **не нужен**.
- Финал: `cargo test` ✅, `cargo llvm-cov --show-missing-lines` (→ 100%),
  smoke-тест `curl POST /barcode/read` + `GET /`.

## Порядок выполнения

1. [x] Хендлер + маршрут + JSON-индекс (`src/main.rs`)
2. [x] Интеграционные тесты (290/290 зелёные)
3. [x] Документация (README en/ru, openapi.json, installation)
4. [x] Web-UI
5. [x] Сборка (без C-тулчейна) + smoke-тест
