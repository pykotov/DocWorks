mod barcode;
mod config;
mod error;
mod files;
mod image;
mod markdown;
mod ocr;
mod pdf;
mod temp;
mod to_pdf;
mod word;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use axum::extract::{rejection::JsonRejection, ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use ::image::{ImageBuffer, Rgba};
use pdfium_render::prelude::Pdfium;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;
use tracing_subscriber::fmt::writer::MakeWriterExt;

use crate::config::Config;
use crate::error::ApiError;
use crate::files::FileKind;
use crate::ocr::OcrPool;
use crate::to_pdf::PageSize;

/// Common application state.
///
/// Общее состояние приложения.
#[derive(Clone)]
pub struct AppState {
    pub cfg: Config,
    pub pool: Arc<OcrPool>,
    pub pdfium: Arc<Pdfium>,
}

/// Converts a [`JsonRejection`] into an [`ApiError`] with the same status so
/// that malformed JSON bodies receive the standard JSON error message
/// instead of axum's default (non-JSON) response.
///
/// Преобразует [`JsonRejection`] в [`ApiError`] с тем же статусом, чтобы
/// некорректные JSON-тела получали стандартное JSON-сообщение об ошибке
/// вместо ответа axum по умолчанию (не JSON).
fn json_rejection_error(rej: JsonRejection) -> ApiError {
    ApiError::new(rej.status(), rej.to_string())
}

fn make_pdfium_in(candidates: Vec<PathBuf>) -> Pdfium {
    // Make sure a subscriber is installed before attempting the bind: the
    // info! below has lazy fields, and if it fires before any subscriber
    // exists, its dispatch closure never runs. In production this is a no-op
    // (the entry point installs the subscriber first).
    // Убедимся, что подписчик установлен до попытки bind: у info! ниже
    // ленивые поля, и если он сработает до появления любого подписчика, его
    // замыкание-диспетчер никогда не выполнится. В проде это no-op (точка
    // входа устанавливает подписчик первой).
    init_tracing(None, true);
    for c in &candidates {
        if c.is_file() {
            match Pdfium::bind_to_library(c) {
                Ok(bindings) => {
                    let candidate = c.display().to_string();
                    tracing::info!(candidate = candidate, "bound an external pdfium");
                    return Pdfium::new(bindings);
                }
                Err(e) => {
                    let candidate = c.display().to_string();
                    tracing::warn!(
                        candidate = candidate,
                        error = %e,
                        "pdfium binding failed, trying the next candidate"
                    );
                }
            }
        }
    }
    tracing::warn!("built-in pdfium not found; relying on the system library");
    Pdfium::default()
}

/// Builds the list of pdfium library candidates (pure function — no I/O,
/// easy to test).
///
/// Строит список кандидатов на библиотеку pdfium (чистая функция — без
/// I/O, легко тестировать).
fn pdfium_candidates(exe_dir: Option<PathBuf>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("DOCWORKS_PDFIUM_PATH") {
        candidates.push(PathBuf::from(p));
    }
    candidates.push(PathBuf::from("pdfium/bin/pdfium.dll"));
    candidates.push(PathBuf::from("pdfium.dll"));
    if let Some(dir) = exe_dir {
        candidates.push(dir.join("pdfium.dll"));
        candidates.push(dir.join("pdfium").join("bin").join("pdfium.dll"));
    }
    candidates
}

fn make_pdfium() -> Pdfium {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from));
    make_pdfium_in(pdfium_candidates(exe_dir))
}

fn parse_image_format(s: &str) -> Result<FileKind, ApiError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Ok(FileKind::Jpg),
        "png" => Ok(FileKind::Png),
        "bmp" => Ok(FileKind::Bmp),
        other => Err(ApiError::bad_request(format!(
            "неизвестный формат изображения '{other}' (допустимы jpg, png или bmp) / unknown image format '{other}' (use jpg, png or bmp)"
        ))),
    }
}

/// Decodes the base64 `data` payload into raw bytes (400 if not valid
/// base64).
///
/// Декодирует base64-нагрузку `data` в сырые байты (400, если не валидный
/// base64).
fn decode_data(b64: &str) -> Result<Vec<u8>, ApiError> {
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| ApiError::bad_request("некорректный base64 в поле 'data' / invalid base64 in the 'data' field"))
}

/// Determines the in-memory image type from its magic bytes (415 if the
/// format is unknown).
///
/// Определяет тип в-памяти изображения по «магическим» байтам (415, если
/// неизвестный).
fn image_kind_from_bytes(bytes: &[u8]) -> Result<FileKind, ApiError> {
    match ::image::guess_format(bytes) {
        Ok(::image::ImageFormat::Png) => Ok(FileKind::Png),
        Ok(::image::ImageFormat::Jpeg) => Ok(FileKind::Jpg),
        Ok(::image::ImageFormat::Bmp) => Ok(FileKind::Bmp),
        _ => Err(ApiError::unsupported_media(
            "data должно быть изображением .jpg, .png или .bmp / data must be a .jpg, .png or .bmp image",
        )),
    }
}

/// What the client sent: a path to a server file or raw bytes.
///
/// Что передал клиент: путь к файлу на сервере или сырые байты.
enum ResolvedInput {
    /// Use the (already validated) `file` path; the handler reads it from disk.
    /// Используем (уже проверенный) путь `file`; хендлер читает его с диска.
    File,
    /// Use these in-memory bytes (base64 was decoded by the caller).
    /// Используем эти в-памяти байты (base64 декодирован источником вызова).
    Data(Vec<u8>),
}

/// Picks the input source, enforcing "exactly one of `file` or `data`" and
/// decoding the base64 up front. Both or neither — 400, as is invalid
/// base64. Shared by every endpoint that accepts both input forms.
///
/// Выбирает источник входа, принудительно требуя «ровно один из `file` или
/// `data`» и декодируя base64 заранее. И оба, и ни один — 400, как и
/// некорректный base64. Общая для всех эндпоинтов, принимающих обе формы
/// входа.
fn resolve_input(file: Option<&str>, data: Option<&str>) -> Result<ResolvedInput, ApiError> {
    match (file, data) {
        (Some(_), Some(_)) => Err(ApiError::bad_request(
            "задайте ровно одно из 'file' (путь) или 'data' (base64-байты) / specify exactly one of 'file' (path) or 'data' (base64 bytes)",
        )),
        (None, None) => Err(ApiError::bad_request(
            "задайте 'file' (путь на сервере) или 'data' (base64-байты) / specify 'file' (server path) or 'data' (base64 bytes)",
        )),
        (Some(_), None) => Ok(ResolvedInput::File),
        (None, Some(b64)) => Ok(ResolvedInput::Data(decode_data(b64)?)),
    }
}

fn content_type(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Jpg => "image/jpeg",
        FileKind::Png => "image/png",
        FileKind::Bmp => "image/bmp",
        FileKind::Pdf => "application/pdf",
        FileKind::Md => "text/markdown; charset=utf-8",
        FileKind::Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    }
}

/// Parses the optional `output` parameter: `"file"` enables the temp-file
/// mode, `"data"` (or absent) keeps the default byte-response.
///
/// Разбирает необязательный параметр `output`: `"file"` включает режим
/// временного файла, `"data"` (или отсутствие) оставляет дефолтный
/// байтовый ответ.
fn parse_output_mode(output: Option<&str>) -> Result<bool, ApiError> {
    match output {
        None | Some("data") => Ok(false),
        Some("file") => Ok(true),
        Some(other) => Err(ApiError::bad_request(format!(
            "неизвестное значение 'output' '{other}' (допустимы 'data' или 'file') / unknown 'output' value '{other}' (use 'data' or 'file')"
        ))),
    }
}

/// Enforces the `temp_id` rule: it is only meaningful with `output='file'`.
/// In file mode the id itself is validated at write time by
/// [`temp::create_temp_file`] (charset check + empty → anonymous).
///
/// Проверяет правило `temp_id`: оно имеет смысл только с `output='file'`.
/// В файловом режиме сам id проверяется при записи функцией
/// [`temp::create_temp_file`] (проверка алфавита + пустой → анонимный).
fn check_temp_id(file_mode: bool, temp_id: Option<&str>) -> Result<(), ApiError> {
    if file_mode || temp_id.is_none() {
        return Ok(());
    }
    Err(ApiError::bad_request(
        "'temp_id' допустим только с output='file' / 'temp_id' is only allowed with output='file'",
    ))
}

/// File extension for a `FileKind` (used when saving temp files).
///
/// Расширение файла для `FileKind` (используется при сохранении
/// временных файлов).
fn ext_of(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Jpg => "jpg",
        FileKind::Png => "png",
        FileKind::Bmp => "bmp",
        FileKind::Pdf => "pdf",
        FileKind::Md => "md",
        FileKind::Docx => "docx",
    }
}

/// Saves `bytes` to a temp file and builds the `{"name": ...}` JSON
/// response for the file-output mode.
///
/// Сохраняет `bytes` во временный файл и строит JSON-ответ
/// `{"name": ...}` для режима файлового вывода.
fn temp_file_response(
    root: &std::path::Path,
    temp_id: Option<&str>,
    ext: &str,
    bytes: Vec<u8>,
) -> Result<Response, ApiError> {
    let name = temp::create_temp_file(root, temp_id, &temp::new_temp_id(), ext, bytes)?;
    Ok(Json(json!({ "name": name })).into_response())
}

/// Builds an `OK` response with an explicit `Content-Type` header.
///
/// Строит `OK`-ответ с явным заголовком `Content-Type`.
fn response_with_ct(body: Vec<u8>, content_type: &'static str) -> Response {
    let mut resp = Response::new(axum::body::Body::from(body));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(content_type),
    );
    resp
}

/// Parses the `pages` body parameter (comma-separated page numbers,
/// 1-based) for a document with `page_count` pages, honouring `max_pages`.
///
/// Разбирает параметр тела `pages` (номера страниц через запятую,
/// нумерация с 1) для документа из `page_count` страниц, с учётом
/// `max_pages`.
fn parse_pages(param: Option<&str>, page_count: usize, max_pages: usize) -> Result<Vec<usize>, ApiError> {
    let limit = max_pages.min(page_count);
    if limit == 0 {
        return Err(ApiError::bad_request("в документе нет страниц / the document has no pages"));
    }

    let Some(s) = param else {
        return Ok((0..limit).collect());
    };

    let mut out: Vec<usize> = Vec::new();
    for part in s.split(',') {
        let t = part.trim();
        if t.is_empty() {
            continue;
        }
        let n = t
            .parse::<usize>()
            .map_err(|_| ApiError::bad_request(format!("некорректный номер страницы '{t}' / invalid page number '{t}'")))?;
        if n == 0 {
            return Err(ApiError::bad_request("нумерация страниц начинается с 1 / page numbering starts at 1"));
        }
        if n > page_count {
            return Err(ApiError::bad_request(format!(
                "страница {n} не найдена (в документе {page_count} страниц) / page {n} not found (document has {page_count} pages)"
            )));
        }
        if !out.contains(&(n - 1)) {
            out.push(n - 1);
        }
    }
    if out.is_empty() {
        return Err(ApiError::bad_request("'pages' должен перечислять хотя бы один номер страницы / 'pages' must list at least one page number"));
    }
    if out.len() > limit {
        return Err(ApiError::bad_request(format!(
            "запрошено {} страниц(а/ы), а DOCWORKS_MAX_PAGES разрешает {limit} / {} page(s) requested, but DOCWORKS_MAX_PAGES allows {limit}",
            out.len(),
            out.len()
        )));
    }
    out.sort_unstable();
    Ok(out)
}

#[derive(Deserialize)]
struct PdfToImageParams {
    /// Path to a PDF on the server (mutually exclusive with `data`).
    /// Путь к PDF на сервере (взаимоисключается с `data`).
    file: Option<String>,
    /// Base64 PDF bytes (mutually exclusive with `file`).
    /// Base64-байты PDF (взаимоисключается с `file`).
    data: Option<String>,
    format: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    npage: Option<u32>,
    output: Option<String>,
    temp_id: Option<String>,
}

#[derive(Deserialize)]
struct PdfToImagesParams {
    /// Path to a PDF on the server (mutually exclusive with `data`).
    /// Путь к PDF на сервере (взаимоисключается с `data`).
    file: Option<String>,
    /// Base64 PDF bytes (mutually exclusive with `file`).
    /// Base64-байты PDF (взаимоисключается с `file`).
    data: Option<String>,
    /// Output format for each page (default: jpg).
    /// Формат вывода для каждой страницы (по умолчанию jpg).
    format: Option<String>,
    /// Optional resize for each page.
    /// Необязательное изменение размера для каждой страницы.
    width: Option<u32>,
    height: Option<u32>,
    /// If both `width` and `height` are given: `true` (default) fits each
    /// page into the frame preserving aspect ratio; `false` — exact
    /// `width x height`.
    /// Если заданы и `width`, и `height`: `true` (по умолчанию) вписывает
    /// каждую страницу в рамку с сохранением пропорций; `false` — точные
    /// `width x height`.
    keep_ratio: Option<bool>,
    output: Option<String>,
    temp_id: Option<String>,
}

#[derive(Deserialize)]
struct ResizeParams {
    /// Path to an image on the server (mutually exclusive with `data`).
    /// Путь к изображению на сервере (взаимоисключается с `data`).
    file: Option<String>,
    /// Base64 image bytes (mutually exclusive with `file`).
    /// Base64-байты изображения (взаимоисключается с `file`).
    data: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    /// If both `width` and `height` are given: `true` (default) fits the
    /// image into the frame preserving aspect ratio; `false` — exact
    /// `width x height`.
    /// Если заданы и `width`, и `height`: `true` (по умолчанию) вписывает
    /// изображение в рамку с сохранением пропорций; `false` — точные
    /// `width x height`.
    keep_ratio: Option<bool>,
    format: Option<String>,
    quality: Option<u8>,
    output: Option<String>,
    temp_id: Option<String>,
}

#[derive(Deserialize)]
struct ImagesToPdfParams {
    /// Comma-separated list of file paths (split in the handler).
    /// Mutually exclusive with `data`.
    /// Список путей к файлам через запятую (разделяется в хендлере).
    /// Взаимоисключается с `data`.
    files: Option<String>,
    /// List of base64 image bytes, one per page (mutually exclusive with
    /// `files`).
    /// Список base64-байтов изображений, по одному на страницу
    /// (взаимоисключается с `files`).
    data: Option<Vec<String>>,
    pagesize: Option<String>,
    margin: Option<f32>,
    output: Option<String>,
    temp_id: Option<String>,
}

#[derive(Deserialize)]
struct MarkdownToPdfParams {
    text: Option<String>,
    file: Option<String>,
    pagesize: Option<String>,
    margin: Option<f32>,
    output: Option<String>,
    temp_id: Option<String>,
}

#[derive(Deserialize)]
struct DocxParams {
    /// Path to a `.docx` on the server (mutually exclusive with `data`).
    /// Путь к `.docx` на сервере (взаимоисключается с `data`).
    file: Option<String>,
    /// Base64 `.docx` bytes (mutually exclusive with `file`).
    /// Base64-байты `.docx` (взаимоисключается с `file`).
    data: Option<String>,
    output: Option<String>,
    temp_id: Option<String>,
}

#[derive(Deserialize)]
struct OcrParams {
    /// Path to an image or PDF on the server (mutually exclusive with `data`).
    /// Путь к изображению или PDF на сервере (взаимоисключается с `data`).
    file: Option<String>,
    /// Base64 image or PDF bytes (mutually exclusive with `file`).
    /// Base64-байты изображения или PDF (взаимоисключается с `file`).
    data: Option<String>,
    pages: Option<String>,
}

#[derive(Deserialize)]
struct BarcodeParams {
    /// Path to an image or PDF on the server (mutually exclusive with `data`).
    /// Путь к изображению или PDF на сервере (взаимоисключается с `data`).
    file: Option<String>,
    /// Base64 image or PDF bytes (mutually exclusive with `file`).
    /// Base64-байты изображения или PDF (взаимоисключается с `file`).
    data: Option<String>,
    /// PDF only: 1-based comma-separated page numbers (default: all, up to
    /// `DOCWORKS_MAX_PAGES`).
    /// Только для PDF: номера страниц через запятую, с 1 (по умолчанию все,
    /// до `DOCWORKS_MAX_PAGES`).
    pages: Option<String>,
    /// Comma-separated symbologies to decode (e.g. "qr,code128,ean13").
    /// Absent → all supported.
    /// Список символов через запятую (например: "qr,code128,ean13").
    /// Не задан → все поддерживаемые.
    formats: Option<String>,
}

/// A decoded barcode / QR symbol annotated with the 1-based page where it
/// was found (always 1 for a single image).
///
/// Распознанный штрих-/QR-код с номером страницы (с 1), где он найден
/// (для одиночного изображения всегда 1).
#[derive(Debug, Clone, PartialEq, Serialize)]
struct BarcodeFound {
    /// The decoded symbol (type, value, optional bbox).
    /// Распознанный символ (тип, значение, опциональные границы).
    #[serde(flatten)]
    sym: barcode::Barcode,
    /// 1-based page number (or 1 for a single image).
    /// Номер страницы (с 1); для одиночного изображения всегда 1.
    page: u32,
}

#[derive(Deserialize)]
struct PdfInfoParams {
    /// Path to a PDF on the server (mutually exclusive with `data`).
    /// Путь к PDF на сервере (взаимоисключается с `data`).
    file: Option<String>,
    /// Base64 PDF bytes (mutually exclusive with `file`).
    /// Base64-байты PDF (взаимоисключается с `file`).
    data: Option<String>,
}

#[derive(Deserialize)]
struct TempAddParams {
    /// Base64 bytes of the file being saved (PDF or image).
    /// Base64-байты сохраняемого файла (PDF или изображение).
    data: String,
    /// Optional group id; if non-empty the file is created under
    /// `<temp_id>/` so the whole group can be deleted in one action.
    /// Необязательный id группы; если не пустой, файл создаётся под
    /// `<temp_id>/`, чтобы всю группу можно было удалить разом.
    temp_id: Option<String>,
}

#[derive(Deserialize)]
struct TempNameParams {
    /// Temp-file name: relative to `DOCWORKS_FILE_ROOT`, of the form
    /// `<id>.<ext>` or `<temp_id>/<id>.<ext>`.
    /// Имя временного файла: относительно `DOCWORKS_FILE_ROOT`, вида
    /// `<id>.<ext>` или `<temp_id>/<id>.<ext>`.
    name: String,
}

#[derive(Deserialize)]
struct TempIdParams {
    /// Group id: all files under `<temp_id>/` are deleted.
    /// Id группы: удаляются все файлы под `<temp_id>/`.
    temp_id: String,
}

// ---------------------------------------------------------------------------
// Хендлеры
// ---------------------------------------------------------------------------

pub async fn root() -> Json<serde_json::Value> {
    Json(json!({
        "name": "docworks",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Local document processing service (JSON POST API)",
        "endpoints": [
            { "method": "GET", "path": "/",                  "description": "this index" },
            { "method": "GET", "path": "/health",            "description": "health check",
              "response": "JSON {\"status\", \"service\", \"version\", \"ocr_backend\" (\"CPU\"|\"GPU\"), \"ocr_pool_size\", \"max_pages\"}" },
            { "method": "POST", "path": "/pdf/to-image",     "description": "render one PDF page to an image",
              "body": ["file or data", "format=jpg|png|bmp (default: jpg)", "width", "height", "npage (1-based, default: 1)", "output=data|file (default: data)", "temp_id (with output=file)"],
              "response": "image bytes, or JSON {\"name\" (temp file, relative to DOCWORKS_FILE_ROOT)} when output=file" },
            { "method": "POST", "path": "/pdf/to-images",    "description": "render all PDF pages to images (limit: DOCWORKS_MAX_PAGES)",
              "body": ["file or data", "format=jpg|png|bmp (default: jpg)", "width", "height", "keep_ratio=true|false (default: true; both sides → fit into the frame)", "output=data|file (default: data)", "temp_id (with output=file)"],
              "response": "JSON array of [{\"page\", \"width\", \"height\", \"mime\", \"data\" (base64)}]; with output=file the \"data\" field is replaced by \"name\" (temp file, relative to DOCWORKS_FILE_ROOT)" },
            { "method": "POST", "path": "/pdf/info",         "description": "PDF properties: page count, version, size, page size, metadata",
              "body": ["file or data"],
              "response": "JSON {\"pages\", \"pdf_version\", \"width\", \"height\", ...}" },
            { "method": "POST", "path": "/image/resize",     "description": "resize an image (aspect ratio preserved if only one side is given; both sides → keep_ratio fits into the frame)",
              "body": ["file or data", "width and/or height", "keep_ratio=true|false (default: true; both sides → fit into the frame preserving aspect ratio; false → exact width x height)", "format (default: input format)", "quality (1-100, jpeg)", "output=data|file (default: data)", "temp_id (with output=file)"],
              "response": "image bytes, or JSON {\"name\" (temp file, relative to DOCWORKS_FILE_ROOT)} when output=file" },
            { "method": "POST", "path": "/images/to-pdf",    "description": "combine images into a single PDF (one page per image)",
              "body": ["files (comma-separated) or data (base64 list)", "pagesize=a4|letter (default: a4)", "margin in mm (default: 10)", "output=data|file (default: data)", "temp_id (with output=file)"],
              "response": "PDF bytes, or JSON {\"name\" (temp file, relative to DOCWORKS_FILE_ROOT)} when output=file" },
            { "method": "POST", "path": "/markdown/to-pdf",  "description": "render markdown text to PDF",
              "body": ["text or file (.md)", "pagesize (default: a4)", "margin in mm (default: 10)", "output=data|file (default: data)", "temp_id (with output=file)"],
              "response": "PDF bytes, or JSON {\"name\" (temp file, relative to DOCWORKS_FILE_ROOT)} when output=file" },
            { "method": "POST", "path": "/docx/to-text",     "description": "convert .docx to plain text (legacy .doc is not supported)",
              "body": ["file (.docx) or data (base64 .docx bytes)", "output=data|file (default: data)", "temp_id (with output=file)"],
              "response": "text/plain bytes, or JSON {\"name\" (temp file, relative to DOCWORKS_FILE_ROOT)} when output=file" },
            { "method": "POST", "path": "/docx/to-markdown", "description": "convert .docx to Markdown (legacy .doc is not supported)",
              "body": ["file (.docx) or data (base64 .docx bytes)", "output=data|file (default: data)", "temp_id (with output=file)"],
              "response": "text/markdown bytes, or JSON {\"name\" (temp file, relative to DOCWORKS_FILE_ROOT)} when output=file" },
            { "method": "POST", "path": "/ocr",              "description": "local OCR of an image or PDF (rusto/PP-OCRv6)",
              "body": ["file or data", "pages (optional, 1-based comma-separated; default: all up to DOCWORKS_MAX_PAGES)"],
              "response": "JSON {\"text\", \"pages\", \"duration_ms\" (total OCR time, ms)}" },
            { "method": "POST", "path": "/barcode/read",     "description": "detect barcodes / QR codes in an image or PDF (offline, zedbar — pure Rust)",
              "body": ["file or data", "pages (optional, PDF only, 1-based comma-separated; default: all up to DOCWORKS_MAX_PAGES)", "formats (optional, comma-separated, e.g. qr,code128,ean13; default: all supported)"],
              "response": "JSON {\"barcodes\": [{\"type\", \"value\", \"page\", \"bbox\" (optional)}], \"pages\", \"duration_ms\" (ms)}" },
            { "method": "POST", "path": "/temp/upload",         "description": "save client data to a temp file under DOCWORKS_FILE_ROOT",
              "body": ["data (base64; PDF or image)", "temp_id (optional group id, [A-Za-z0-9_-])"],
              "response": "JSON {\"name\" (relative to DOCWORKS_FILE_ROOT)}" },
            { "method": "POST", "path": "/temp/delete",      "description": "delete one temp file by name",
              "body": ["name (relative to DOCWORKS_FILE_ROOT)"],
              "response": "JSON {\"name\"}" },
            { "method": "POST", "path": "/temp/clean","description": "delete all temp files of a group",
              "body": ["temp_id ([A-Za-z0-9_-])"],
              "response": "JSON {\"temp_id\"}" },
            { "method": "POST", "path": "/temp/download",             "description": "read the bytes of a temp file by name (final result)",
              "body": ["name (relative to DOCWORKS_FILE_ROOT)"],
              "response": "raw bytes (application/octet-stream)" },
        ],
        "note": "Endpoints accept either 'file' (a server path, resolved relative to DOCWORKS_FILE_ROOT) or 'data' (base64 bytes); specify exactly one. The byte endpoints also accept output=file + temp_id to save the result to a temp file under DOCWORKS_FILE_ROOT instead of returning the bytes. There is no temp-file listing endpoint: file names are unguessable (CSPRNG).",
    }))
}

pub async fn health(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": "docworks",
        "version": env!("CARGO_PKG_VERSION"),
        "ocr_backend": ocr::ocr_backend_label(),
        "ocr_pool_size": state.pool.len(),
        "max_pages": state.cfg.max_pages,
    }))
}

async fn pdf_to_image(
    State(state): State<Arc<AppState>>,
    body: Result<Json<PdfToImageParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let file_mode = parse_output_mode(p.output.as_deref())?;
    check_temp_id(file_mode, p.temp_id.as_deref())?;
    let page_no = p.npage.unwrap_or(1);
    if page_no < 1 {
        return Err(ApiError::bad_request("'npage' должен быть >= 1 / 'npage' must be >= 1"));
    }
    let out_kind = match p.format.as_deref() {
        Some(f) => parse_image_format(f)?,
        None => FileKind::Jpg,
    };

    let src = resolve_input(p.file.as_deref(), p.data.as_deref())?;
    let bytes = match src {
        ResolvedInput::File => {
            let path = files::resolve_path(&state.cfg.file_root, p.file.as_deref().unwrap())?;
            files::read_file(&path, FileKind::Pdf)?
        }
        ResolvedInput::Data(b) => {
            if !b.starts_with(b"%PDF") {
                return Err(ApiError::unsupported_media(
                    "data должно быть файлом PDF (ожидается заголовок %PDF) / data must be a PDF file (%PDF header expected)",
                ));
            }
            b
        }
    };

    let doc = pdf::load_document(&state.pdfium, &bytes)?;
    let img = pdf::render_page_to_image(&doc, (page_no as usize) - 1, state.cfg.pdf_render_scale)?;
    let (w, h) = img.dimensions();
    // `/pdf/to-image` keeps its long-standing exact-width/height semantics.
    // `/pdf/to-image` сохраняет давние точные width/height (без сохранения пропорций).
    let (tw, th) = image::target_size(w, h, p.width, p.height, false);
    let final_img = if (tw, th) != (w, h) { image::resize(&img, tw, th) } else { img };
    let out = image::encode(&final_img, out_kind, None).expect("image encoding cannot fail after a successful render");

    if file_mode {
        return temp_file_response(&state.cfg.file_root, p.temp_id.as_deref(), ext_of(out_kind), out);
    }
    Ok(response_with_ct(out, content_type(out_kind)))
}

/// Renders **all** PDF pages into images (limited by `DOCWORKS_MAX_PAGES`)
/// and returns them as a JSON array.
///
/// Each array element describes one page: its number (1-based), pixel
/// dimensions, MIME type, and the base64 image bytes.
///
/// Отрисовывает **все** страницы PDF в изображения (лимит `DOCWORKS_MAX_PAGES`)
/// и возвращает их JSON-массивом.
///
/// Каждый элемент массива описывает одну страницу: её номер (с 1),
/// пиксельные размеры, MIME-тип и base64-байты изображения.
async fn pdf_to_images(
    State(state): State<Arc<AppState>>,
    body: Result<Json<PdfToImagesParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let file_mode = parse_output_mode(p.output.as_deref())?;
    check_temp_id(file_mode, p.temp_id.as_deref())?;
    let out_kind = match p.format.as_deref() {
        Some(f) => parse_image_format(f)?,
        None => FileKind::Jpg,
    };

    let src = resolve_input(p.file.as_deref(), p.data.as_deref())?;
    let bytes = match src {
        ResolvedInput::File => {
            let path = files::resolve_path(&state.cfg.file_root, p.file.as_deref().unwrap())?;
            files::read_file(&path, FileKind::Pdf)?
        }
        ResolvedInput::Data(b) => {
            if !b.starts_with(b"%PDF") {
                return Err(ApiError::unsupported_media(
                    "data должно быть файлом PDF (ожидается заголовок %PDF) / data must be a PDF file (%PDF header expected)",
                ));
            }
            b
        }
    };

    let doc = pdf::load_document(&state.pdfium, &bytes)?;
    // `parse_pages(None, ...)` selects all pages (up to DOCWORKS_MAX_PAGES)
    // and rejects a document with no pages.
    // `parse_pages(None, ...)` выбирает все страницы (лимит DOCWORKS_MAX_PAGES)
    // и отклоняет документ без страниц.
    let pages = parse_pages(None, pdf::page_count(&doc), state.cfg.max_pages)?;
    let images = pdf::pdf_to_images(&doc, &pages, state.cfg.pdf_render_scale)
        .expect("rendering cannot fail after a successful document load");

    let keep_ratio = p.keep_ratio.unwrap_or(true);
    let mut items: Vec<serde_json::Value> = Vec::with_capacity(images.len());
    for (i, img) in images.into_iter().enumerate() {
        let (w, h) = img.dimensions();
        let (tw, th) = image::target_size(w, h, p.width, p.height, keep_ratio);
        let final_img = if (tw, th) != (w, h) {
            image::resize(&img, tw, th)
        } else {
            img
        };
        let (fw, fh) = final_img.dimensions();
        let out = image::encode(&final_img, out_kind, None)
            .expect("image encoding cannot fail after a successful render");
        if file_mode {
            let name = temp::create_temp_file(
                &state.cfg.file_root,
                p.temp_id.as_deref(),
                &temp::new_temp_id(),
                ext_of(out_kind),
                out,
            )?;
            items.push(json!({
                "page": pages[i] + 1,
                "width": fw,
                "height": fh,
                "mime": content_type(out_kind),
                "name": name,
            }));
        } else {
            items.push(json!({
                "page": pages[i] + 1,
                "width": fw,
                "height": fh,
                "mime": content_type(out_kind),
                "data": base64::engine::general_purpose::STANDARD.encode(&out),
            }));
        }
    }

    let body = serde_json::Value::Array(items);
    Ok(response_with_ct(body.to_string().into_bytes(), "application/json"))
}

async fn image_resize(
    State(state): State<Arc<AppState>>,
    body: Result<Json<ResizeParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let file_mode = parse_output_mode(p.output.as_deref())?;
    check_temp_id(file_mode, p.temp_id.as_deref())?;
    if p.width.is_none() && p.height.is_none() {
        return Err(ApiError::bad_request("задайте 'width' и/или 'height' / specify 'width' and/or 'height'"));
    }
    let src = resolve_input(p.file.as_deref(), p.data.as_deref())?;
    let (bytes, in_kind) = match src {
        ResolvedInput::File => {
            let path = files::resolve_path(&state.cfg.file_root, p.file.as_deref().unwrap())?;
            let kind = files::file_kind(&path)
                .filter(|k| matches!(k, FileKind::Jpg | FileKind::Png | FileKind::Bmp))
                .ok_or_else(|| ApiError::unsupported_media("файл входа должен быть .jpg, .png или .bmp / input file must be a .jpg, .png or .bmp image"))?;
            let bytes = files::read_file(&path, kind)?;
            (bytes, kind)
        }
        ResolvedInput::Data(b) => {
            let kind = image_kind_from_bytes(&b)?;
            (b, kind)
        }
    };

    let out_kind = match p.format.as_deref() {
        Some(f) => parse_image_format(f)?,
        None => in_kind,
    };
    let quality = p.quality.map(|q| q.clamp(1, 100));

    let out = image::transform(&bytes, in_kind, out_kind, p.width, p.height, p.keep_ratio.unwrap_or(true), quality)?;
    if file_mode {
        return temp_file_response(&state.cfg.file_root, p.temp_id.as_deref(), ext_of(out_kind), out);
    }
    Ok(response_with_ct(out, content_type(out_kind)))
}

async fn images_to_pdf(
    State(state): State<Arc<AppState>>,
    body: Result<Json<ImagesToPdfParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let file_mode = parse_output_mode(p.output.as_deref())?;
    check_temp_id(file_mode, p.temp_id.as_deref())?;
    let pagesize = match p.pagesize.as_deref() {
        Some(s) => s.parse::<PageSize>()?,
        None => PageSize::A4,
    };
    let margin = p.margin.unwrap_or(10.0).clamp(0.0, 60.0);

    let mut images: Vec<ImageBuffer<Rgba<u8>, Vec<u8>>> = Vec::new();
    match (p.files.as_deref(), p.data.as_ref()) {
        (Some(_), Some(_)) => {
            return Err(ApiError::bad_request(
                "задайте ровно одно из 'files' (пути) или 'data' (список base64) / specify exactly one of 'files' (paths) or 'data' (a base64 list)",
            ))
        }
        (None, None) => {
            return Err(ApiError::bad_request(
                "задайте 'files' (пути через запятую) или 'data' (список base64) / specify 'files' (comma-separated paths) or 'data' (a base64 list)",
            ))
        }
        (Some(file_str), None) => {
            let file_list: Vec<String> = file_str
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if file_list.is_empty() {
                return Err(ApiError::bad_request("'files' должен перечислять хотя бы один путь / 'files' must list at least one path"));
            }
            for f in &file_list {
                let path = files::resolve_path(&state.cfg.file_root, f)?;
                let kind = files::file_kind(&path)
                    .filter(|k| matches!(k, FileKind::Jpg | FileKind::Png | FileKind::Bmp))
                    .ok_or_else(|| {
                        ApiError::unsupported_media(format!("файл '{f}' должен быть .jpg, .png или .bmp / file '{f}' must be a .jpg, .png or .bmp image"))
                    })?;
                let bytes = files::read_file(&path, kind)?;
                images.push(image::decode(&bytes, kind)?);
            }
        }
        (None, Some(b64_list)) => {
            if b64_list.is_empty() {
                return Err(ApiError::bad_request("'data' должен перечислять хотя бы одно base64-изображение / 'data' must list at least one base64 image"));
            }
            for b64 in b64_list {
                let bytes = decode_data(b64)?;
                let kind = image_kind_from_bytes(&bytes)?;
                images.push(image::decode(&bytes, kind)?);
            }
        }
    }

    let out = to_pdf::images_to_pdf(&images, pagesize, margin)
        .expect("building a PDF from a non-empty image list cannot fail");
    if file_mode {
        return temp_file_response(&state.cfg.file_root, p.temp_id.as_deref(), ext_of(FileKind::Pdf), out);
    }
    Ok(response_with_ct(out, content_type(FileKind::Pdf)))
}

async fn markdown_to_pdf(
    State(state): State<Arc<AppState>>,
    body: Result<Json<MarkdownToPdfParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let file_mode = parse_output_mode(p.output.as_deref())?;
    check_temp_id(file_mode, p.temp_id.as_deref())?;
    let text = match (&p.text, &p.file) {
        (Some(t), _) => t.clone(),
        (None, Some(f)) => {
            let path = files::resolve_path(&state.cfg.file_root, f)?;
            let bytes = files::read_file(&path, FileKind::Md)?;
            String::from_utf8(bytes)
                .map_err(|_| ApiError::bad_request("markdown-файл не является корректным UTF-8 / markdown file is not valid UTF-8"))?
        }
        (None, None) => return Err(ApiError::bad_request("задайте 'text' или 'file' / specify 'text' or 'file'")),
    };

    let pagesize = match p.pagesize.as_deref() {
        Some(s) => s.parse::<PageSize>()?,
        None => PageSize::A4,
    };
    let margin = p.margin.unwrap_or(10.0).clamp(0.0, 60.0);

    let out = markdown::markdown_to_pdf(&text, &state.cfg.fonts_dir, pagesize, margin)?;
    if file_mode {
        return temp_file_response(&state.cfg.file_root, p.temp_id.as_deref(), ext_of(FileKind::Pdf), out);
    }
    Ok(response_with_ct(out, content_type(FileKind::Pdf)))
}

/// Shared core of `/docx/to-text` and `/docx/to-markdown`: resolve the input
/// (file or data), parse the document, then render it via `render`.
///
/// Общий кор `/docx/to-text` и `/docx/to-markdown`: разрешить вход
/// (file или data), разобрать документ, затем отрендерить через `render`.
async fn docx_convert(
    state: Arc<AppState>,
    body: Result<Json<DocxParams>, JsonRejection>,
    render: fn(&word::Docx) -> String,
    out_ct: &'static str,
    out_ext: &'static str,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let file_mode = parse_output_mode(p.output.as_deref())?;
    check_temp_id(file_mode, p.temp_id.as_deref())?;

    let bytes = match resolve_input(p.file.as_deref(), p.data.as_deref())? {
        ResolvedInput::File => {
            let path = files::resolve_path(&state.cfg.file_root, p.file.as_deref().unwrap())?;
            // A legacy binary `.doc` deserves a dedicated hint instead of a
            // generic "not a .docx" message.
            // Устаревшему бинарному `.doc` полагается отдельная подсказка,
            // а не общее сообщение «не файл .docx».
            if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .as_deref()
                == Some("doc")
            {
                return Err(ApiError::unsupported_media(
                    "устаревшие бинарные файлы .doc не поддерживаются — сохраните документ заново как .docx / legacy binary .doc files are not supported — save the document again as .docx",
                ));
            }
            files::read_file(&path, FileKind::Docx)?
        }
        ResolvedInput::Data(b) => {
            if !b.starts_with(b"PK\x03\x04") {
                return Err(ApiError::unsupported_media(
                    "data должно быть файлом .docx (ожидается заголовок ZIP); бинарные .doc (Word 97-2003) не поддерживаются — сохраните документ как .docx / data must be a .docx file (ZIP header expected); binary .doc (Word 97-2003) is not supported — save the document as .docx",
                ));
            }
            b
        }
    };

    let doc = word::parse(&bytes)?;
    let out = render(&doc).into_bytes();
    if file_mode {
        return temp_file_response(&state.cfg.file_root, p.temp_id.as_deref(), out_ext, out);
    }
    Ok(response_with_ct(out, out_ct))
}

/// `/docx/to-text`: convert a `.docx` to plain text.
///
/// `/docx/to-text`: преобразовать `.docx` в обычный текст.
async fn docx_to_text(
    State(state): State<Arc<AppState>>,
    body: Result<Json<DocxParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    docx_convert(state, body, word::to_text, "text/plain; charset=utf-8", "txt").await
}

/// `/docx/to-markdown`: convert a `.docx` to Markdown.
///
/// `/docx/to-markdown`: преобразовать `.docx` в Markdown.
async fn docx_to_markdown(
    State(state): State<Arc<AppState>>,
    body: Result<Json<DocxParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    docx_convert(state, body, word::to_markdown, "text/markdown; charset=utf-8", "md").await
}

async fn ocr_handler(
    State(state): State<Arc<AppState>>,
    body: Result<Json<OcrParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let src = resolve_input(p.file.as_deref(), p.data.as_deref())?;
    let (bytes, kind) = match src {
        ResolvedInput::File => {
            let path = files::resolve_path(&state.cfg.file_root, p.file.as_deref().unwrap())?;
            let kind = files::file_kind(&path).ok_or_else(|| {
                ApiError::unsupported_media("файл должен быть .jpg, .png, .bmp или .pdf / file must be a .jpg, .png, .bmp or .pdf")
            })?;
            let bytes = files::read_file(&path, kind)?;
            (bytes, kind)
        }
        ResolvedInput::Data(b) => {
            // The %PDF header marks a PDF; everything else is treated as an image.
            // Заголовок %PDF маркирует PDF; всё остальное определяется как изображение.
            let kind = if b.starts_with(b"%PDF") {
                FileKind::Pdf
            } else {
                image_kind_from_bytes(&b)?
            };
            (b, kind)
        }
    };

    let images: Vec<ImageBuffer<Rgba<u8>, Vec<u8>>> = match kind {
        FileKind::Pdf => {
            let doc = pdf::load_document(&state.pdfium, &bytes)?;
            let page_count = pdf::page_count(&doc);
            let pages = parse_pages(p.pages.as_deref(), page_count, state.cfg.max_pages)?;
            pdf::pdf_to_images(&doc, &pages, state.cfg.pdf_render_scale)
                .expect("rendering cannot fail after a successful document load")
        }
        other => vec![image::decode(&bytes, other)?],
    };

    let started = std::time::Instant::now();
    let mut parts: Vec<String> = Vec::new();
    for (i, im) in images.iter().enumerate() {
        let page = i + 1;
        let png = image::encode(im, FileKind::Png, None).expect("PNG encoding of a decoded image cannot fail");
        match ocr::recognize(&state.pool, &png) {
            Ok(t) if !t.trim().is_empty() => parts.push(t),
            Ok(_) => tracing::warn!(page = page, "OCR returned empty text"),
            Err(e) => {
                // Pass the pool error through: exhaustion is a retryable 503
                // (see AGENTS.md); other failures keep their own status
                // instead of collapsing into a 500.
                // Пропускаем ошибку пула как есть: исчерпание — это 503,
                // который клиент может повторить (см. AGENTS.md); остальные
                // сбои сохраняют собственный статус, а не схлопываются в 500.
                tracing::error!(page = page, error = %e, "OCR failed");
                return Err(e);
            }
        }
    }

    let body = json!({
        "text": parts.join("\n"),
        "pages": images.len(),
        "duration_ms": started.elapsed().as_millis() as u64,
    });
    Ok(response_with_ct(body.to_string().into_bytes(), "application/json"))
}

/// `/barcode/read`: detect barcodes / QR codes in an image or PDF (offline,
/// zedbar — pure Rust, no C toolchain). For PDF input — up to
/// `DOCWORKS_MAX_PAGES` pages per request.
///
/// `/barcode/read`: распознавание штрих-/QR-кодов в изображении или PDF
/// (офлайн, zedbar — чистый Rust, без C-тулчейна). Для PDF — до
/// `DOCWORKS_MAX_PAGES` страниц за запрос.
async fn barcode_read(
    State(state): State<Arc<AppState>>,
    body: Result<Json<BarcodeParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let src = resolve_input(p.file.as_deref(), p.data.as_deref())?;
    let (bytes, kind) = match src {
        ResolvedInput::File => {
            let path = files::resolve_path(&state.cfg.file_root, p.file.as_deref().unwrap())?;
            let kind = files::file_kind(&path).ok_or_else(|| {
                ApiError::unsupported_media("файл должен быть .jpg, .png, .bmp или .pdf / file must be a .jpg, .png, .bmp or .pdf")
            })?;
            let bytes = files::read_file(&path, kind)?;
            (bytes, kind)
        }
        ResolvedInput::Data(b) => {
            // The %PDF header marks a PDF; everything else is treated as an image.
            // Заголовок %PDF маркирует PDF; всё остальное — изображение.
            let kind = if b.starts_with(b"%PDF") {
                FileKind::Pdf
            } else {
                image_kind_from_bytes(&b)?
            };
            (b, kind)
        }
    };

    let formats = p.formats.as_deref().map(barcode::parse_formats).transpose()?;

    let images: Vec<ImageBuffer<Rgba<u8>, Vec<u8>>> = match kind {
        FileKind::Pdf => {
            let doc = pdf::load_document(&state.pdfium, &bytes)?;
            let page_count = pdf::page_count(&doc);
            let pages = parse_pages(p.pages.as_deref(), page_count, state.cfg.max_pages)?;
            pdf::pdf_to_images(&doc, &pages, state.cfg.pdf_render_scale)
                .expect("rendering cannot fail after a successful document load")
        }
        other => {
            if p.pages.is_some() {
                return Err(ApiError::bad_request(
                    "'pages' применяется только к PDF / the 'pages' parameter applies to PDF only"
                ));
            }
            vec![image::decode(&bytes, other)?]
        }
    };

    let started = std::time::Instant::now();
    let mut barcodes: Vec<BarcodeFound> = Vec::new();
    for (i, im) in images.iter().enumerate() {
        let page = (i + 1) as u32;
        for sym in barcode::scan_image(im.clone(), formats.as_deref())? {
            barcodes.push(BarcodeFound { sym, page });
        }
    }

    let body = json!({
        "barcodes": barcodes,
        "pages": images.len(),
        "duration_ms": started.elapsed().as_millis() as u64,
    });
    Ok(response_with_ct(body.to_string().into_bytes(), "application/json"))
}

/// Describe a PDF: page count, version, first-page geometry, paper size, and
/// document metadata. Accepts `file` (a server path) or `data` (base64).
///
/// Описать PDF: число страниц, версия, геометрия первой страницы, формат бумаги
/// и метаданные документа. Принимает `file` (путь на сервере) или `data` (base64).
async fn pdf_info(
    State(state): State<Arc<AppState>>,
    body: Result<Json<PdfInfoParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };

    let src = resolve_input(p.file.as_deref(), p.data.as_deref())?;
    let bytes = match src {
        ResolvedInput::File => {
            let path = files::resolve_path(&state.cfg.file_root, p.file.as_deref().unwrap())?;
            files::read_file(&path, FileKind::Pdf)?
        }
        ResolvedInput::Data(b) => {
            if !b.starts_with(b"%PDF") {
                return Err(ApiError::unsupported_media(
                    "data должно быть файлом PDF (ожидается заголовок %PDF) / data must be a PDF file (%PDF header expected)",
                ));
            }
            b
        }
    };

    let doc = pdf::load_document(&state.pdfium, &bytes)?;
    let pages = pdf::page_count(&doc);
    if pages == 0 {
        return Err(ApiError::bad_request("в PDF нет страниц для описания / the PDF has no pages to describe"));
    }
    // `pages > 0` was checked above, so page 0 always exists.
    // Выше проверено `pages > 0`, поэтому страница 0 всегда существует.
    let page = doc.pages().get(0).expect("page 0 exists because the document has pages");

    let width = page.width().value;
    let height = page.height().value;
    let body = json!({
        "pages": pages,
        "file_size": bytes.len(),
        "pdf_version": pdf::version_label(doc.version()),
        "width": width,
        "height": height,
        "orientation": pdf::orientation_label(page.orientation()),
        "paper_size": pdf::paper_size_label(width, height),
        "metadata": pdf::metadata_map(&doc),
    });
    Ok(response_with_ct(body.to_string().into_bytes(), "application/json"))
}

/// Saves the client bytes (base64 `data`) to a temp file under
/// `DOCWORKS_FILE_ROOT` and returns its name relative to `DOCWORKS_FILE_ROOT`.
/// The type is detected from the header: `%PDF` → `.pdf`, otherwise an image
/// (415 if unknown).
///
/// Сохраняет байты клиента (base64 `data`) во временный файл под
/// `DOCWORKS_FILE_ROOT` и возвращает его имя относительно `DOCWORKS_FILE_ROOT`. Тип
/// определяется по заголовку: `%PDF` → `.pdf`, иначе изображение (415, если неизвестен).
async fn temp_upload(
    State(state): State<Arc<AppState>>,
    body: Result<Json<TempAddParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let bytes = decode_data(&p.data)?;
    let ext = temp::sniff_extension(&bytes)?;
    let name = temp::create_temp_file(
        &state.cfg.file_root,
        p.temp_id.as_deref(),
        &temp::new_temp_id(),
        &ext,
        bytes,
    )?;
    Ok(Json(json!({ "name": name })).into_response())
}

/// Deletes a single temp file by name (relative to `DOCWORKS_FILE_ROOT`).
///
/// Удаляет один временный файл по имени (относительно `DOCWORKS_FILE_ROOT`).
async fn temp_delete(
    State(state): State<Arc<AppState>>,
    body: Result<Json<TempNameParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    temp::delete_temp_file(&state.cfg.file_root, &p.name)?;
    Ok(Json(json!({ "name": p.name })).into_response())
}

/// Deletes all temp files of one group (the `<temp_id>/` subdirectory);
/// 404 if the group does not exist.
///
/// Удаляет все временные файлы одной группы (подкаталог `<temp_id>/`);
/// 404, если группа не существует.
async fn temp_clean(
    State(state): State<Arc<AppState>>,
    body: Result<Json<TempIdParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    temp::delete_temp_files_by_id(&state.cfg.file_root, &p.temp_id)?;
    Ok(Json(json!({ "temp_id": p.temp_id })).into_response())
}

/// Reads the raw bytes of a temp file by name (fetching the final result).
/// There is deliberately **no listing endpoint**: temp file names are
/// CSPRNG-generated (16 bytes → 32 hex) and unguessable, so the only access
/// to a file is its exact name as returned at creation time.
///
/// Читает сырые байты временного файла по имени (получение итогового результата).
/// Листинга файлов **нет**: имена temp-файлов генерируются CSPRNG (16 байт → 32 hex)
/// и не поддаются угадыванию, поэтому единственный способ доступа к файлу —
/// точное имя, возвращённое при создании.
async fn temp_download(
    State(state): State<Arc<AppState>>,
    body: Result<Json<TempNameParams>, JsonRejection>,
) -> Result<Response, ApiError> {
    let p = match body {
        Ok(Json(p)) => p,
        Err(rej) => return Err(json_rejection_error(rej)),
    };
    let bytes = temp::read_temp_file(&state.cfg.file_root, &p.name)?;
    Ok(response_with_ct(bytes, "application/octet-stream"))
}

/// The TCP address the HTTP listener binds to.
///
/// With an API key the service is safe on all interfaces; without one,
/// the network is opened only by an explicit `DOCWORKS_ALLOW_PUBLIC_BIND`
/// from the operator. Default: localhost only.
///
/// TCP-адрес, к которому HTTP-слушатель делает bind.
///
/// С API-ключом сервис безопасен на всех интерфейсах; без него сеть
/// открывает только явный `DOCWORKS_ALLOW_PUBLIC_BIND` от оператора.
/// По умолчанию: только localhost.
fn bind_ip(api_key: Option<&str>, allow_public_bind: bool) -> Ipv4Addr {
    if api_key.is_some() || allow_public_bind {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    }
}

/// A human-readable scope label for the startup log: "all interfaces"
/// when the listener is on a wildcard address, otherwise "local only".
///
/// `#[inline(never)]` keeps the if/else branches in this function's body
/// (covered by the unit test below) instead of inlining them into every call.
///
/// Человекочитаемая метка области для лога запуска: «все интерфейсы»,
/// если слушатель в wildcard-адресе, иначе «только локальный».
///
/// `#[inline(never)]` держит ветки if/else в теле этой функции (покрыты
/// юнит-тестом ниже), а не сводит их в каждый вызов.
#[inline(never)]
fn scope_label(ip: Ipv4Addr) -> &'static str {
    if ip.is_unspecified() {
        "все интерфейсы / all interfaces"
    } else {
        "только локальный / local only"
    }
}

/// The individual `name = value` lines of the configuration echo, in a fixed
/// order. Shared by the one-line summary (the log file) and the multi-line
/// console echo (one setting per line). The service version leads the list;
/// the API key is **never** printed — only whether it is set. The OCR
/// backend (CPU/GPU) is reported separately, after the pool is initialised —
/// see `run_server`.
///
/// Отдельные строки вида `название = значение` эхо конфигурации,
/// в фиксированном порядке. Используются и однострочным резюме (файл лога),
/// и многострочным эхо в консоли (каждая настройка — отдельная строка).
/// Список начинается с версии сервиса; API-ключ **никогда** не печатается —
/// только факт наличия. Бэкенд OCR (CPU/GPU) сообщается отдельно, после
/// инициализации пула — см. `run_server`.
#[inline(never)]
fn config_fields(cfg: &Config) -> Vec<String> {
    let scope = scope_label(bind_ip(cfg.api_key.as_deref(), cfg.allow_public_bind));
    let api_key = if cfg.api_key.is_some() {
        "задан / set"
    } else {
        "не задан / not set"
    };
    vec![
        format!("version = {}", env!("CARGO_PKG_VERSION")),
        format!("port = {}", cfg.port),
        format!("file_root = {}", cfg.file_root.display()),
        format!("fonts_dir = {}", cfg.fonts_dir.display()),
        format!("ocr_models_dir = {}", cfg.ocr_models_dir.display()),
        format!("ocr_pool_size = {}", cfg.ocr_pool_size),
        format!("max_pages = {}", cfg.max_pages),
        format!("pdf_render_scale = {}", cfg.pdf_render_scale),
        format!("bind = {}", scope),
        format!("api_key = {}", api_key),
    ]
}

/// A one-line human-readable echo of the active configuration
/// (written to the log file at startup).
///
/// Однострочный человекочитаемый эхо активной конфигурации
/// (записывается в файл лога при старте).
#[inline(never)]
fn config_summary(cfg: &Config) -> String {
    config_fields(cfg).join(" | ")
}

/// A multi-line echo of the active configuration — one setting per line —
/// intended to be printed to the console (stderr) at startup.
///
/// Многострочный эхо активной конфигурации — каждая настройка отдельной
/// строкой — предназначен для вывода в консоль (stderr) при старте.
#[inline(never)]
fn config_lines(cfg: &Config) -> String {
    config_fields(cfg).join("\n")
}

/// Constant-time string comparison: XOR all bytes into a single accumulator
/// so the comparison does not bail out early on the first mismatch.
///
/// Сравнение строк за константное время: XOR всех байт в один аккумулятор,
/// чтобы сравнение не выходило раньше на первом несовпадающем байте.
fn const_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Extracts the client's API key: the trimmed `X-API-Key` header
/// takes priority; otherwise the `Authorization: Bearer <key>` scheme
/// (scheme case-insensitive, per RFC 7235).
///
/// Достаёт API-ключ клиента: заголовок `X-API-Key` (обрезанный)
/// имеет приоритет; иначе схема `Authorization: Bearer <key>`
/// (схема без учёта регистра, по RFC 7235).
fn api_key_from_headers(headers: &HeaderMap) -> Option<String> {
    if let Some(v) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        let k = v.trim();
        if !k.is_empty() {
            return Some(k.to_string());
        }
    }
    if let Some(v) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        if let Some((scheme, key)) = v.trim().split_once(' ') {
            if scheme.eq_ignore_ascii_case("bearer") {
                // `key` is the tail after the first space in an already-trimmed
                // string, so it cannot consist of whitespace only.
                // `key` — хвост после первого пробела в уже обрезанной
                // строке, поэтому он не может состоять только из пробелов.
                return Some(key.trim().to_string());
            }
        }
    }
    None
}

/* ── Built-in web UI (vanilla HTML/CSS/JS, compiled into the binary) ── */
/* ── Встроенный веб-интерфейс (vanilla HTML/CSS/JS, скомпилирован в бинарник) ── */

/// The UI page. `include_str!` is relative to `src/main.rs`.
///
/// Страница интерфейса. `include_str!` — относительно `src/main.rs`.
const UI_INDEX_HTML: &str = include_str!("../web/index.html");

/// The UI client-side script.
///
/// Клиентский скрипт интерфейса.
const UI_APP_JS: &str = include_str!("../web/app.js");

/// The UI stylesheet.
///
/// Стилевой файл интерфейса.
const UI_STYLE_CSS: &str = include_str!("../web/style.css");

/// Static UI "shell" paths that must stay accessible without an API key:
/// a browser cannot attach `X-API-Key` to a top-level document request
/// (only to XHR/fetch), so the shell is public — all data endpoints remain
/// protected. `GET /` (the JSON index) is **not** part of this exception.
///
/// Пути статической «оболочки» интерфейса, которая должна оставаться
/// доступной без API-ключа: браузер не может прикрепить `X-API-Key` к
/// верхнеуровневому запросу документа (только к XHR/fetch), поэтому оболочка
/// публична — все data-эндпоинты остаются защищёнными. `GET /` (JSON-индекс)
/// в это исключение **не** входит.
fn ui_shell_path(path: &str) -> bool {
    matches!(
        path,
        "/ui" | "/ui/" | "/ui/app.js" | "/ui/style.css"
    )
}

/// Serves one of the built-in UI assets; unknown paths under `/ui/`
/// get the standard 404 JSON error. The route list additionally registers
/// a `{*rest}` catch-all so any other `/ui/...` request falls into the
/// `_` arm.
///
/// Раздаёт один из встроенных ассетов интерфейса; неизвестные пути
/// под `/ui/` получают стандартную 404 JSON-ошибку. Список роутов
/// дополнительно регистрирует catch-all `{*rest}`, чтобы любой другой
/// запрос `/ui/...` попадал в ветку `_`.
async fn ui_asset(req: Request) -> Result<Response, ApiError> {
    match req.uri().path() {
        "/ui/" => Ok(response_with_ct(
            UI_INDEX_HTML.as_bytes().to_vec(),
            "text/html; charset=utf-8",
        )),
        "/ui/app.js" => Ok(response_with_ct(
            UI_APP_JS.as_bytes().to_vec(),
            "application/javascript; charset=utf-8",
        )),
        "/ui/style.css" => Ok(response_with_ct(
            UI_STYLE_CSS.as_bytes().to_vec(),
            "text/css; charset=utf-8",
        )),
        _ => Err(ApiError::not_found(
            "неизвестный путь UI (для открытия интерфейса используйте /ui/) / unknown UI path (use /ui/ to open the interface)",
        )),
    }
}

/// Redirects the bare `/ui` to the canonical `/ui/`.
///
/// Перенаправляет «голый» `/ui` на канонический `/ui/`.
async fn ui_redirect() -> Response {
    Response::builder()
        .status(301)
        .header("location", "/ui/")
        .body(axum::body::Body::from(
            "moved permanently: use /ui/ / перемещено навсегда: используйте /ui/",
        ))
        .unwrap()
}

/// Optional API-key protection.
///
/// If the service runs without `DOCWORKS_API_KEY`, all requests pass
/// through unchanged. If a key is set, every route except `GET /health`
/// requires `X-API-Key: <key>` or `Authorization: Bearer <key>`;
/// otherwise — 401 with the standard JSON error body.
///
/// One exception: the `GET /` index is public for **local** (loopback)
/// clients. The exception only applies when a key is **absent** — an
/// **invalid** key is still rejected with 401, and a non-local peer
/// must always authenticate. The peer address comes from `ConnectInfo`,
/// which is populated only in production (via
/// `into_make_service_with_connect_info`); when it is missing — as in the
/// oneshot test harness — the client is treated as non-local and
/// authentication is mandatory (fail-closed).
///
/// Second exception: the static UI shell (`/ui`, `/ui/`,
/// `/ui/app.js`, `/ui/style.css` — see [`ui_shell_path`]) is always public,
/// because a browser cannot attach `X-API-Key` to a top-level document
/// request. All data endpoints remain protected.
///
/// Необязательная защита по API-ключу.
///
/// Если сервис запущен без `DOCWORKS_API_KEY`, все запросы проходят
/// без изменений. Если ключ задан, все роуты, кроме `GET /health`,
/// требуют `X-API-Key: <key>` или `Authorization: Bearer <key>`;
/// иначе — 401 со стандартным JSON-телом ошибки.
///
/// Одно исключение: индекс `GET /` публичен для **локальных** (loopback)
/// клиентов. Исключение действует только при **отсутствующем** ключе —
/// **неверный** ключ всё равно отклоняется с 401, а нелокальный peer
/// всегда обязан пройти аутентификацию. Адрес peer приходит из `ConnectInfo`,
/// который заполняется только в проде (через
/// `into_make_service_with_connect_info`); когда его нет — как в oneshot
/// тест-харнесе — клиент считается нелокальным и аутентификация обязательна
/// (fail-closed).
///
/// Второе исключение: статическая оболочка интерфейса (`/ui`, `/ui/`,
/// `/ui/app.js`, `/ui/style.css` — см. [`ui_shell_path`]) всегда публична,
/// т.к. браузер не может прикрепить `X-API-Key` к верхнеуровневому запросу
/// документа. Все data-эндпоинты остаются защищёнными.
async fn api_key_auth(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let Some(expected) = &state.cfg.api_key else {
        return Ok(next.run(req).await);
    };
    if req.uri().path() == "/health" || ui_shell_path(req.uri().path()) {
        return Ok(next.run(req).await);
    }
    let key = api_key_from_headers(&headers);
    if req.method().as_str() == "GET" && req.uri().path() == "/" && key.is_none() {
        if peer.is_some_and(|Extension(ConnectInfo(a))| a.ip().is_loopback()) {
            return Ok(next.run(req).await);
        }
    }
    match key {
        Some(k) if const_eq(&k, expected) => Ok(next.run(req).await),
        Some(_) => Err(ApiError::unauthorized("неверный API-ключ / invalid API key")),
        None => Err(ApiError::unauthorized(
            "отсутствует API-ключ: пришлите X-API-Key или Authorization: Bearer <key> / API key is missing: send X-API-Key or Authorization: Bearer <key>",
        )),
    }
}

/// Builds the axum router (public for integration tests).
///
/// Собирает axum-роутер (открыт для интеграционных тестов).
pub fn build_app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(root))
        .route("/health", get(health))
        .route("/pdf/to-image", post(pdf_to_image))
        .route("/pdf/to-images", post(pdf_to_images))
        .route("/pdf/info", post(pdf_info))
        .route("/image/resize", post(image_resize))
        .route("/images/to-pdf", post(images_to_pdf))
        .route("/markdown/to-pdf", post(markdown_to_pdf))
        .route("/docx/to-text", post(docx_to_text))
        .route("/docx/to-markdown", post(docx_to_markdown))
        .route("/ocr", post(ocr_handler))
        .route("/barcode/read", post(barcode_read))
        .route("/temp/upload", post(temp_upload))
        .route("/temp/delete", post(temp_delete))
        .route("/temp/clean", post(temp_clean))
        .route("/temp/download", post(temp_download))
        .route("/ui", get(ui_redirect))
        .route("/ui/", get(ui_asset))
        .route("/ui/app.js", get(ui_asset))
        .route("/ui/style.css", get(ui_asset))
        .route("/ui/{*rest}", get(ui_asset))
        .layer(axum::middleware::from_fn_with_state(state.clone(), api_key_auth))
        .layer(TraceLayer::new_for_http())
        .layer(CorsLayer::permissive())
        // Documented behavior: no request-body size limit. Without this layer
        // axum's default 2 MB body limit (applied by the `Json`/`Bytes`
        // extractors) rejects large uploads with a 413 and an EMPTY body
        // before the handler runs, which the UI cannot distinguish from a
        // broken service.
        .layer(DefaultBodyLimit::disable())
        .with_state(state)
}

/// Initializes the process-wide tracing subscriber (idempotent).
///
/// With a `log_file`, events are always written to that file (created if
/// missing, including parent directories). Whether they are *also* mirrored
/// to stderr is decided by `mirror_stderr`:
///
/// - `false` (console mode) — file only. The console is kept clean so it shows
///   just the configuration dump (printed separately, unfilterable by
///   `RUST_LOG`); the verbose startup/request log lines go to the log file.
/// - `true` (service mode) — file + stderr. In the SCM session 0 stderr is
///   not visible, so only the file survives; the mirror is harmless.
///
/// If the file cannot be opened, the subscriber falls back to stderr so a bad
/// log path never blocks startup. With `None`, events go to stderr (used in
/// tests and as a pre-bind safety net, where no log file is configured yet).
///
/// `try_init` is used (the result is ignored) so repeated calls — as in
/// tests installing their own subscriber in parallel — never panic; the
/// first successful installation wins, the rest are no-ops.
///
/// Инициализирует process-wide подписчика tracing (идемпотентно).
///
/// При заданном `log_file` события всегда пишутся в этот файл (создаётся,
/// если его нет, включая родительские каталоги). Дублируются ли они *ещё и*
/// в stderr, решает `mirror_stderr`:
///
/// - `false` (консольный режим) — только файл. Консоль остаётся чистой и
///   показывает лишь дамп конфигурации (печатается отдельно, `RUST_LOG` его
///   не прячет); подробные строки лога старта/запросов уходят в файл.
/// - `true` (режим службы) — файл + stderr. В сессии 0 SCM stderr не виден,
///   так что остаётся только файл; дублирование безвредно.
///
/// Если файл нельзя открыть, подписчик падает на stderr, чтобы плохой путь
/// лога никогда не мешал старту. При `None` события идут в stderr
/// (используется в тестах и как страховка до bind, когда файл лога ещё
/// не задан).
///
/// Используется `try_init` (результат игнорируется), чтобы повторные вызовы —
/// как в тестах, устанавливающих собственный подписчик параллельно — никогда
/// не падали; побеждает первая успешная установка, остальные — no-op.
fn init_tracing(log_file: Option<&std::path::Path>, mirror_stderr: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let subscriber = tracing_subscriber::fmt().with_env_filter(filter);
    match log_file {
        None => {
            // No log file (tests / pre-bind safety net): stderr is the only
            // sink available.
            // Файла лога нет (тесты / страховка до bind): stderr — единственный
            // доступный приёмник.
            let _ = subscriber.try_init();
        }
        Some(path) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::File::options().create(true).append(true).open(path) {
                Ok(file) => {
                    if mirror_stderr {
                        // Dual output: log file + stderr (service mode).
                        // Двойной вывод: файл лога + stderr (режим службы).
                        let _ = subscriber
                            .with_writer(std::io::stderr.and(file))
                            .try_init();
                    } else {
                        // File only (console mode): keep the console clean.
                        // Только файл (консольный режим): консоль остаётся чистой.
                        let _ = subscriber.with_writer(file).try_init();
                    }
                }
                Err(err) => {
                    eprintln!(
                        "docworks: failed to open the log file {:?} ({err}); falling back to stderr / не удалось открыть файл лога {:?} ({err}); переключаюсь на stderr",
                        path.display(),
                        path.display()
                    );
                    let _ = subscriber.try_init();
                }
            }
        }
    }
}

/// Assembles the shared application state (OCR pool + pdfium) from the config.
///
/// Собирает общее состояние приложения (OCR-пул + pdfium) из конфигурации.
fn build_state(cfg: &Config) -> anyhow::Result<Arc<AppState>> {
    let models_dir = ocr::resolve_models_dir(&cfg.ocr_models_dir.to_string_lossy())?;
    let pool = OcrPool::new(&models_dir, cfg.ocr_pool_size)?;
    let pdfium = make_pdfium();

    Ok(Arc::new(AppState {
        cfg: cfg.clone(),
        pool: Arc::new(pool),
        pdfium: Arc::new(pdfium),
    }))
}

/// Test hook: the smoke test flips this flag to ask the running `main()`
/// to shut down cleanly. Never set in production.
///
/// Тест-хук: smoke-тест переключает этот флаг, чтобы попросить
/// работающий `main()` корректно завершиться. В проде он никогда не ставится.
static SHUTDOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Polls the `SHUTDOWN` flag until it is set.
///
/// Опрашивает флаг `SHUTDOWN`, пока он не будет поставлен.
async fn shutdown_signal() {
    loop {
        if SHUTDOWN.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// The Windows service name. Defined unconditionally so the pure helpers
/// below (`parse_cli_mode`, `is_service_invocation`) and their tests can
/// reference it on any platform.
///
/// Имя службы Windows. Определено без условий, чтобы чистые хелперы ниже
/// (`parse_cli_mode`, `is_service_invocation`) и их тесты могли на него
/// ссылаться на любой платформе.
const SERVICE_NAME: &str = "DocWorks";

/// CLI mode `--install` / `--uninstall` (service registration management).
///
/// CLI-режим `--install` / `--uninstall` (управление регистрацией службы).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliMode {
    Install,
    Uninstall,
}

/// Picks `--install` / `--uninstall` from the process arguments (index 0
/// — the program name — is skipped). If both are set, `--install` wins;
/// other arguments are ignored.
///
/// Выбирает `--install` / `--uninstall` из аргументов процесса (индекс 0
/// — имя программы, пропускается). Если оба заданы, побеждает `--install`;
/// прочие аргументы игнорируются.
fn parse_cli_mode(args: &[String]) -> Option<CliMode> {
    let (mut install, mut uninstall) = (false, false);
    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--install" => install = true,
            "--uninstall" => uninstall = true,
            _ => {}
        }
    }
    if install {
        Some(CliMode::Install)
    } else if uninstall {
        Some(CliMode::Uninstall)
    } else {
        None
    }
}

/// `true` when the process was started by the SCM: per the windows-service
/// contract, argument 1 carries the service name.
///
/// `true`, когда процесс запущен SCM: по договору windows-service
/// аргумент 1 несёт имя службы.
fn is_service_invocation(args: &[String]) -> bool {
    args.get(1).map_or(false, |a| a == SERVICE_NAME)
}

/// Console (foreground) start: logs under the current directory,
/// default `DOCWORKS_FILE_ROOT` — `DocWorksTemp` next to the executable.
///
/// Консольный (фоновый) запуск: логи под текущим каталогом,
/// дефолтный `DOCWORKS_FILE_ROOT` — `DocWorksTemp` рядом с исполняемым файлом.
fn console_run() -> anyhow::Result<()> {
    let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    run_from_base(base, false)
}

/// Best-effort creation of the `DOCWORKS_FILE_ROOT` directory. On failure only
/// a warning is logged and the server keeps running: clients can still supply
/// files as base64 `data`, and `output: "file"` requests will simply fail.
///
/// Создание каталога `DOCWORKS_FILE_ROOT` «best-effort». При ошибке только
/// предупреждение в лог, сервер продолжает работу: клиенты всё равно могут
/// передавать файлы как base64 `data`, а запросы `output: "file"` просто
/// завершатся ошибкой.
fn ensure_file_root(path: &Path) {
    if let Err(e) = std::fs::create_dir_all(path) {
        // Hoist the field values into plain `String`s: lazy field expressions
        // inside the tracing macro are only evaluated by an active subscriber,
        // which makes their lines uncoverable in tests.
        // Поднимаем значения полей в простые `String`: ленивые выражения полей
        // внутри макроса tracing оцениваются только активным сабскрайбером, из-за
        // чего эти строки невозможно покрыть тестами.
        let root = path.display().to_string();
        let error = e.to_string();
        tracing::warn!(root, error, "could not create DOCWORKS_FILE_ROOT directory");
    }
}

/// The shared body of the console and service starts: load the config,
/// resolve the mode-dependent default file root (and create it),
/// point tracing at the resolved log file, and serve requests until
/// `SHUTDOWN` is set.
///
/// Общее тело консольного и служебного запусков: загрузить конфиг,
/// разрешить дефолтный каталог файлов в зависимости от режима (и создать
/// его), направить tracing в разрешённый файл лога и обслуживать запросы,
/// пока не будет поставлен `SHUTDOWN`.
fn run_from_base(base: PathBuf, is_service: bool) -> anyhow::Result<()> {
    let mut cfg = Config::from_env();
    // The default file root depends on the run mode: console → `<dir(exe)>/DocWorksTemp`,
    // service → `%APPDATA%/DocWorksTemp`. An explicit `DOCWORKS_FILE_ROOT` wins.
    // Дефолтный каталог файлов зависит от режима запуска: консоль → `<dir(exe)>/DocWorksTemp`,
    // служба → `%APPDATA%/DocWorksTemp`. Явный `DOCWORKS_FILE_ROOT` имеет приоритет.
    let explicit_root = std::env::var("DOCWORKS_FILE_ROOT")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    cfg.file_root = crate::config::resolve_file_root(explicit_root.as_deref(), is_service);
    // Log events always go to the log file. They are also mirrored to stderr
    // in service mode (harmless — session 0 hides stderr), but NOT in console
    // mode: there the console is reserved for the configuration dump (printed
    // separately below), so the verbose log lines stay in the file.
    // События лога всегда уходят в файл лога. В режиме службы они дополнительно
    // дублируются в stderr (безвредно — сессия 0 скрывает stderr), а в
    // консольном режиме — нет: там консоль зарезервирована под дамп
    // конфигурации (печатается отдельно ниже), поэтому подробные строки
    // остаются в файле.
    init_tracing(Some(&log_file_path(&base)), is_service);
    // Make sure the file root exists: temp files and `output: "file"` results land here.
    // Убеждаемся, что каталог существует: сюда падают temp-файлы и результаты `output: "file"`.
    ensure_file_root(&cfg.file_root);
    // Hoist the path `display` so tracing fields are plain values
    // (lazy field expressions run only when a subscriber evaluates them).
    // Поднимаем display путей, чтобы поля tracing были обычными значениями
    // (ленивые выражения полей выполняются только когда подписчик их оценивает).
    let file_root = cfg.file_root.display().to_string();
    let models_dir = cfg.ocr_models_dir.display().to_string();
    tracing::info!(
        port = cfg.port,
        file_root = file_root,
        models_dir = models_dir,
        pool = cfg.ocr_pool_size,
        "starting docworks"
    );
    // Echo of the active configuration at startup (API key masked).
    // Duplicates the client-facing hint (port + bind scope). Hoisted into a
    // local for the same lazy-field reason as above.
    // Эхо активной конфигурации при старте (API-ключ замаскирован). Дублирует
    // подсказку для клиентов (порт + область bind). Поднято в локальную по той
    // же причине ленивых полей, что и выше.
    let summary = config_summary(&cfg);
    tracing::info!(summary = %summary, "docworks configuration");
    // Console mode only: print each setting on its own line straight to stderr.
    // This is not a tracing event, so no RUST_LOG filter can hide it — in
    // release builds the console would otherwise be silent about the active
    // configuration.
    // Только в консольном режиме: печатаем каждую настройку отдельной строкой
    // напрямую в stderr. Это не событие tracing, поэтому никакой фильтр
    // RUST_LOG его не спрячет — в release-сборке иначе консоль молчала бы
    // об активной конфигурации.
    if !is_service {
        eprintln!("{}", config_lines(&cfg));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(run_server(cfg, is_service))
}

/// Resolves the log file path for this run: the trimmed `DOCWORKS_LOG_FILE`
/// environment variable if set and non-empty, otherwise
/// `<base>/logs/docworks.log`.
///
/// In service mode `base` is the executable's directory: under the SCM the
/// CWD is `System32`, which must not be written to.
///
/// Разрешает путь файла лога для этого запуска: обрезанная переменная
/// окружения `DOCWORKS_LOG_FILE`, если задана и не пустая, иначе
/// `<base>/logs/docworks.log`.
///
/// В режиме службы `base` — каталог исполняемого файла: под SCM CWD —
/// `System32`, куда писать нельзя.
fn log_file_path(base: &std::path::Path) -> PathBuf {
    let from_env = std::env::var("DOCWORKS_LOG_FILE")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    match from_env {
        Some(path) => PathBuf::from(path),
        None => base.join("logs").join("docworks.log"),
    }
}

/// The main serving loop: build state/app, bind, and serve.
/// `axum::serve` blocks until `SHUTDOWN` is set (service Stop/Shutdown,
/// the smoke-test flag, or process termination), then returns control.
///
/// Основной цикл обслуживания: собрать state/app, сделать bind и
/// обслуживать. `axum::serve` блокируется, пока не будет поставлен
/// `SHUTDOWN` (Stop/Shutdown службы, флаг smoke-теста или завершение
/// процесса), затем возвращает управление.
async fn run_server(cfg: Config, is_service: bool) -> anyhow::Result<()> {
    let state = build_state(&cfg)?;
    // The OCR backend is known only after pool initialisation: with the `gpu`
    // feature the CUDA backend registers itself inside `OcrPool::new` (and
    // degrades to CPU when no driver is present). Hoisted to a local so the
    // call is an unconditional line — see the same pattern below for `scope`.
    // Бэкенд OCR известен только после инициализации пула: при фиче `gpu`
    // CUDA-бэкенд регистрируется внутри `OcrPool::new` (и откатывается на
    // CPU, если драйвера нет). Поднято в локальную переменную, чтобы вызов
    // был безусловной строкой — как ниже с `scope`.
    let backend = ocr::ocr_backend_label();
    tracing::info!(ocr_backend = %backend, "docworks ocr backend");
    if !is_service {
        // Console mode: tracing events go to the log file only, so echo the
        // backend to stderr next to the configuration dump.
        // Консольный режим: события tracing уходят только в файл лога,
        // поэтому дублируем бэкенд в stderr рядом с дампом конфигурации.
        eprintln!("ocr_backend = {backend}");
    }
    let app = build_app(state);

    let ip = bind_ip(cfg.api_key.as_deref(), cfg.allow_public_bind);
    let addr = std::net::SocketAddr::from((ip, cfg.port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let addr = addr.to_string();
    // Evaluate the scope label *outside* the macro: `tracing::info!` captures
    // field values in a value provider that runs only when the level is
    // enabled, so an inline function call as a field would never run (and be
    // counted as uncovered) in a test without a subscriber. Binding it to a
    // local keeps the call on an unconditional line, like `addr` above.
    // Оцениваем метку области *вне* макроса: `tracing::info!` захватывает
    // значения полей в value provider, который выполняется только когда
    // уровень включён, поэтому инлайновый вызов функции как поля никогда бы
    // не выполнился (и не считался бы покрытым) в тесте без подписчика.
    // Связывание с локальной переменной держит вызов на безусловной строке,
    // как `addr` выше.
    let scope = scope_label(ip);
    tracing::info!(addr = addr, scope = scope, "docworks listening");
    // `into_make_service_with_connect_info` populates `ConnectInfo`, which
    // the auth middleware reads to recognize `GET /` from a loopback peer.
    // `into_make_service_with_connect_info` заполняет `ConnectInfo`, который
    // читает middleware аутентификации, чтобы `GET /` можно было распознать
    // как loopback.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .expect("the docworks serve loop ends only on process teardown");

    Ok(())
}

/// Resolves the process role from the command line:
/// `--install`/`--uninstall` manage service registration, an SCM invocation
/// (arg 1 == `SERVICE_NAME`) starts the service loop, anything else serves
/// in console mode.
///
/// Разбирает роль процесса по командной строке:
/// `--install`/`--uninstall` управляют регистрацией службы, вызов SCM
/// (arg 1 == `SERVICE_NAME`) запускает служебный цикл, всё остальное
/// обслуживает в консольном режиме.
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(mode) = parse_cli_mode(&args) {
        return run_cli_command(mode);
    }
    if is_service_invocation(&args) {
        return run_service();
    }
    console_run()
}

// ---------------------------------------------------------------------------
// Windows service glue (code that talks to the SCM; documented coverage
// exception — see README).
// ---------------------------------------------------------------------------
// Клей службы Windows (код, обращённый к SCM; задокументированное
// исключение по покрытию — см. README).
// ---------------------------------------------------------------------------

#[cfg(windows)]
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
#[cfg(windows)]
use windows_service::service_control_handler::ServiceControlHandlerResult;

/// The service control handler: `Stop`/`Shutdown` flip the global
/// `SHUTDOWN` flag that the graceful shutdown in `run_server` watches;
/// everything else is reported as not implemented.
///
/// Обработчик управления службой: `Stop`/`Shutdown` переключают глобальный
/// флаг `SHUTDOWN`, за которым следит graceful shutdown в `run_server`;
/// остальное отчитывается как не реализованное.
#[cfg(windows)]
fn service_control_hook(event: ServiceControl) -> ServiceControlHandlerResult {
    match event {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Stop | ServiceControl::Shutdown => {
            SHUTDOWN.store(true, std::sync::atomic::Ordering::SeqCst);
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    }
}

/// The entry point the windows-service dispatcher calls on its background
/// thread: report StartPending, then Running (accepting Stop), run the
/// shared serve loop (logs in the executable's directory), then report
/// Stopped.
///
/// Точка входа, которую вызывает диспетчер windows-service на своём
/// фоновом потоке: сообщить StartPending, затем Running (принимая Stop),
/// выполнить общий цикл serve (логи в каталог исполняемого файла),
/// затем сообщить Stopped.
#[cfg(windows)]
fn my_service_main(_args: Vec<std::ffi::OsString>) {
    let event_handler =
        windows_service::service_control_handler::register(SERVICE_NAME, service_control_hook)
            .expect("registering the service control handler failed");

    let status = |state: ServiceState, controls: ServiceControlAccept| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: controls,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: std::time::Duration::ZERO,
        process_id: None,
    };
    let _ = event_handler.set_service_status(status(
        ServiceState::StartPending,
        ServiceControlAccept::empty(),
    ));
    // Report Running (accepting Stop) *before* the blocking serve loop. Up to
    // this call the SCM keeps the service in START_PENDING, and with an empty
    // `controls_accepted` it marks the service NOT_STOPPABLE, so `sc stop`
    // could not reach `service_control_hook`. The dispatcher thread is already
    // attached here, so a Stop request is delivered while we are serving.
    // Сообщаем Running (принимая Stop) *до* блокирующего цикла serve. До этого
    // вызова SCM держит службу в START_PENDING, а при пустом
    // `controls_accepted` помечает службу NOT_STOPPABLE, и `sc stop` не сможет
    // добраться до `service_control_hook`. Поток диспетчера здесь уже
    // подключён, поэтому запрос Stop доставляется, пока мы обслуживаем.
    let _ = event_handler.set_service_status(status(
        ServiceState::Running,
        ServiceControlAccept::STOP,
    ));

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    run_from_base(exe_dir, true).expect("the docworks service loop ended with an error");

    let _ = event_handler
        .set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty()));
}

#[cfg(windows)]
windows_service::define_windows_service!(ffi_service_main, my_service_main);

/// Entry on SCM process start: hand control to the windows-service
/// dispatcher, which blocks until the service is stopped.
///
/// Вход при запуске процесса SCM: передать управление диспетчеру
/// windows-service, который блокируется, пока служба не остановится.
#[cfg(windows)]
fn run_service() -> anyhow::Result<()> {
    windows_service::service_dispatcher::start(SERVICE_NAME, ffi_service_main).map_err(anyhow::Error::from)
}

#[cfg(not(windows))]
fn run_service() -> anyhow::Result<()> {
    anyhow::bail!("запуск как служба Windows доступен только на Windows / running as a Windows service is only available on Windows")
}

/// Handles `--install` / `--uninstall`. They talk to the Windows Service
/// Control Manager, so they are Windows-only and require administrator
/// privileges.
///
/// Обрабатывает `--install` / `--uninstall`. Они обращаются к Windows
/// Service Control Manager, поэтому доступны только на Windows и требуют
/// прав администратора.
fn run_cli_command(mode: CliMode) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        match mode {
            CliMode::Install => install_service()?,
            CliMode::Uninstall => uninstall_service()?,
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = mode;
        anyhow::bail!("--install/--uninstall доступны только на Windows / --install/--uninstall are only available on Windows")
    }
}

/// Assembles the service metadata used by `--install` (pure — unit-tested).
///
/// Собирает метаданные службы, используемые `--install` (чистая — тестируется).
#[cfg(windows)]
fn service_info() -> windows_service::service::ServiceInfo {
    use std::ffi::OsString;

    windows_service::service::ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from("DocWorks — локальная обработка документов"),
        service_type: ServiceType::OWN_PROCESS,
        start_type: windows_service::service::ServiceStartType::AutoStart,
        error_control: windows_service::service::ServiceErrorControl::Normal,
        executable_path: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("docworks.exe")),
        // The SCM starts the process with this binary's path on the command
        // line, so under the SCM `argv[1]` becomes `SERVICE_NAME`. `main()`
        // relies on this to take the service branch (`run_service`); without
        // this argument the process would fall into `console_run`, and the SCM
        // would time out (1053) waiting for a connection that never comes.
        // Kept in sync with `is_service_invocation`.
        // SCM запускает процесс с путём к этому бинарнику в командной строке,
        // поэтому под SCM `argv[1]` становится `SERVICE_NAME`. `main()`
        // полагается на это, чтобы пойти по служебной ветке (`run_service`);
        // без этого аргумента процесс упал бы в `console_run`, и SCM
        // дождался бы таймаута (1053), ожидая соединение, которое не
        // наступит. Держим синхронно с `is_service_invocation`.
        launch_arguments: vec![OsString::from(SERVICE_NAME)],
        dependencies: Vec::new(),
        account_name: None,
        account_password: None,
    }
}

/// Registers the service in the SCM (`--install`).
///
/// Регистрирует службу в SCM (`--install`).
#[cfg(windows)]
fn install_service() -> anyhow::Result<()> {
    use windows_service::service::ServiceAccess;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let service_manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )?;
    let service_info = service_info();
    let service = service_manager.create_service(&service_info, ServiceAccess::CHANGE_CONFIG)?;
    // `ServiceInfo` has no description field — set it after creation.
    // У `ServiceInfo` нет поля описания — задаём его после создания.
    service.set_description(
        "Служба локальной обработки документов: изображение/PDF в текст \
         (офлайн-OCR), текст в PDF, PDF в изображения. API: http://localhost:12549",
    )?;
    println!("служба '{SERVICE_NAME}' установлена / service '{SERVICE_NAME}' installed; запустите: sc start {SERVICE_NAME} / start it with: sc start {SERVICE_NAME}");
    Ok(())
}

/// `true` when `err` means the service is not in the SCM database
/// (Win32 `ERROR_SERVICE_DOES_NOT_EXIST` = 1060). SCM errors arrive boxed as
/// `windows_service::Error::Winapi(io::Error)`, so that wrapper type must be
/// unwrapped before reading the raw code.
///
/// `true`, когда `err` означает, что службы нет в базе SCM
/// (Win32 `ERROR_SERVICE_DOES_NOT_EXIST` = 1060). Ошибки SCM приходят
/// в боксе как `windows_service::Error::Winapi(io::Error)`, поэтому этот
/// обёрточный тип нужно раскрыть, прежде чем читать сырой код.
#[cfg(windows)]
fn is_not_installed(err: &(dyn std::error::Error + 'static)) -> bool {
    const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
    match err.downcast_ref::<windows_service::Error>() {
        Some(windows_service::Error::Winapi(io_err)) => {
            io_err.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST)
        }
        _ => false,
    }
}

/// Removes the service from the SCM (`--uninstall`).
///
/// `delete()` only marks the record for removal; the record leaves the
/// database once the service is stopped and all handles are closed, so we
/// stop it if needed and poll until the record is gone.
///
/// Удаляет службу из SCM (`--uninstall`).
///
/// `delete()` лишь помечает запись на удаление; запись уходит из базы,
/// когда служба остановлена и все handles закрыты, поэтому при необходимости
/// останавливаем её и опрашиваем, пока запись не исчезнет.
#[cfg(windows)]
fn uninstall_service() -> anyhow::Result<()> {
    use windows_service::service::{ServiceAccess, ServiceState};
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

    let service_manager =
        ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE;

    let service = match service_manager.open_service(SERVICE_NAME, access) {
        Ok(service) => service,
        Err(e) if is_not_installed(&e) => {
            println!("служба '{SERVICE_NAME}' не установлена / service '{SERVICE_NAME}' is not installed");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };

    service.delete()?;
    if service.query_status()?.current_state != ServiceState::Stopped {
        service.stop()?;
    }
    drop(service);

    // Wait (bounded) for the SCM to finish removing the record.
    // Ждём (ограниченно), пока SCM не завершит удаление записи.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match service_manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS) {
            Ok(_) => {} // still present — keep waiting / ещё есть — продолжаем ждать
            Err(e) if is_not_installed(&e) => break,
            Err(_) => {} // transient (e.g. the service is pending) — retry / временная (напр. служба pending) — повторить
        }
        if std::time::Instant::now() >= deadline {
            anyhow::bail!("служба '{SERVICE_NAME}' всё ещё зарегистрирована после удаления; остановите её вручную и повторите / service '{SERVICE_NAME}' is still registered after removal; stop it manually and retry");
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    println!("служба '{SERVICE_NAME}' удалена / service '{SERVICE_NAME}' removed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use std::io::{Read, Write};
    use std::path::Path;
    use http::StatusCode as Code;
    use tower::ServiceExt; // for oneshot

    fn state_with(cfg: Config, pool: OcrPool, pdfium: Pdfium) -> Arc<AppState> {
        Arc::new(AppState {
            cfg,
            pool: Arc::new(pool),
            pdfium: Arc::new(pdfium),
        })
    }

    fn app() -> Router {
        let cfg = Config::default();
        let models = Path::new("models");
        // The OCR models live in the repository.
        // OCR-модели лежат в репозитории.
        let pool = OcrPool::new(models, 1).expect("initialize OCR pool");
        let pdfium = make_pdfium_in(vec![
            PathBuf::from("pdfium/bin/pdfium.dll"),
            PathBuf::from("pdfium.dll"),
        ]);
        build_app(state_with(cfg, pool, pdfium))
    }

    fn get(app: &Router, uri: &str) -> (Code, Vec<u8>, String) {
        let body = Body::empty();
        let req = Request::builder().method(Method::GET).uri(uri).body(body).unwrap();
        futures::executor::block_on(async {
            let resp = app.clone().oneshot(req).await.unwrap();
            let status = resp.status();
            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap_or("").to_string())
                .unwrap_or_default();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec();
            (status, bytes, ct)
        })
    }

    /// POSTs a JSON body to `path` (Content-Type is set, as the `Json`
    /// extractor requires) and returns `(status, body bytes, content-type)`.
    ///
    /// POST JSON-тела в `path` (Content-Type задан, как требует `Json`-
    /// экстрактор) и возвращает `(status, body bytes, content-type)`.
    fn post_json(app: &Router, path: &str, body: &str) -> (Code, Vec<u8>, String) {
        let req = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        futures::executor::block_on(async {
            let resp = app.clone().oneshot(req).await.unwrap();
            let status = resp.status();
            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap_or("").to_string())
                .unwrap_or_default();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec();
            (status, bytes, ct)
        })
    }

    fn fixtures_root() -> PathBuf {
        PathBuf::from("tests/fixtures")
    }

    /// Writes an empty (text-less) PNG to `path` (overwrites an existing file).
    ///
    /// Пишет пустой (без текста) PNG в `path` (перезаписывает существующий файл).
    fn ensure_blank_png_at(path: &Path) {
        let img = ImageBuffer::from_pixel(64, 64, Rgba([255u8, 255, 255, 255]));
        // Swap the file atomically: write to a temp file with a unique name in
        // the same directory, then rename into place. The temp name keeps the
        // `.png` extension so that `save` still picks the PNG codec. This fixture
        // is shared, and other tests read it concurrently; a plain
        // truncate-then-write `save` could show a reader a truncated/empty file
        // mid-write, and that would fail the image-format sniffer (415).
        // Подменяем файл атомарно: пишем в temp-файл с уникальным именем в том
        // же каталоге, затем переименовываем на место. У temp-имени сохраняется
        // расширение `.png`, чтобы `save` по-прежнему выбирал PNG-кодек. Эта
        // фикстура общая, и другие тесты читают её конкурентно; обычный
        // truncate-then-write `save` мог бы показать читающему усечённый/пустой
        // файл посреди записи, и тот бы не прошёл sniffer формата изображения (415).
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let stem = path.file_stem().expect("fixture path has a stem").to_string_lossy().into_owned();
        let tmp = path.with_file_name(format!("{}.{}.png", SEQ.fetch_add(1, Ordering::Relaxed), stem));
        img.save(&tmp).expect("write fixture blank.png (temp)");
        std::fs::rename(&tmp, path).expect("rename fixture blank.png into place");
    }

    /// Ensures an empty (text-less) PNG exists in the fixtures dir,
    /// so the empty OCR-result branch can be exercised.
    ///
    /// Обеспечивает наличие пустого (без текста) PNG в каталоге фикстур,
    /// чтобы ветку пустого результата OCR можно было прогнать.
    fn ensure_blank_png() {
        // The fixture is always (re)written so the save branch stays covered.
        // Фикстура всегда (пере)записывается, чтобы ветка save оставалась покрытой.
        ensure_blank_png_at(Path::new("tests/fixtures/blank.png"));
    }

    /// Base64-encodes raw bytes (STANDARD alphabet, as the API expects).
    ///
    /// Base64-кодирует сырые байты (алфавит STANDARD, как ожидает API).
    fn b64_bytes(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// Base64-encodes the bytes of a fixture file.
    ///
    /// Base64-кодирует байты файла-фикстуры.
    fn b64_fixture(name: &str) -> String {
        let bytes = std::fs::read(fixtures_root().join(name)).expect("fixture exists");
        b64_bytes(&bytes)
    }

    /// Encodes a small, valid image in memory (there are no JPG/BMP fixtures on disk).
    ///
    /// Кодирует маленькое корректное изображение в памяти (JPG/BMP фикстур на диске нет).
    fn small_image(fmt: FileKind) -> String {
        let img = ImageBuffer::from_pixel(8, 8, Rgba([255u8, 0, 0, 255]));
        let bytes = crate::image::encode(&img, fmt, None).expect("in-memory encoding cannot fail");
        b64_bytes(&bytes)
    }

    fn app_with_root(root: PathBuf) -> Router {
        let mut cfg = Config::default();
        cfg.file_root = root;
        let models = Path::new("models");
        let pool = OcrPool::new(models, 1).expect("initialize OCR pool");
        let pdfium = make_pdfium_in(vec![
            PathBuf::from("pdfium/bin/pdfium.dll"),
            PathBuf::from("pdfium.dll"),
        ]);
        build_app(state_with(cfg, pool, pdfium))
    }

    /// An app whose OCR pool has **zero** engines (no `rusto` initialization,
    /// so construction is cheap). Enough for tests that fail *before* grabbing
    /// an engine (bad body, bad file, decode failure, …).
    ///
    /// Приложение, у которого в OCR-пуле **ноль** движков (без инициализации
    /// `rusto`, поэтому конструировать дёшево). Хватает для тестов, которые
    /// падают *до* получения движка (плохое тело, плохой файл, сбой декодирования, …).
    fn app_pool_zero(root: PathBuf) -> Router {
        let mut cfg = Config::default();
        cfg.file_root = root;
        let pool = OcrPool::new(Path::new("models"), 0).expect("initialize OCR pool");
        let pdfium = make_pdfium_in(vec![
            PathBuf::from("pdfium/bin/pdfium.dll"),
            PathBuf::from("pdfium.dll"),
        ]);
        build_app(state_with(cfg, pool, pdfium))
    }

    /// Asks the OS for a free port (bind on :0 and read the assigned port).
    ///
    /// Достаёт свободный порт у ОС (bind на :0 и читаем назначенный порт).
    fn free_port() -> u16 {
        std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// Ensures a valid (not corrupt) PNG exists for the sharing-violation tests;
    /// a separate file, so the concurrent tests reading `sample_invoice.png`
    /// are not affected by the exclusive handle we hold.
    ///
    /// Обеспечивает наличие корректного (не битого) PNG для тестов
    /// sharing-violation; отдельный файл, чтобы конкурентные тесты, читающие
    /// `sample_invoice.png`, не страдали от эксклюзивного handle, который мы держим.
    #[cfg(windows)]
    fn ensure_locked_png() {
        let p = Path::new("tests/fixtures/locked.png");
        let img = ImageBuffer::from_pixel(16, 16, Rgba([0u8, 0, 0, 255]));
        img.save(p).expect("write fixture locked.png");
    }

    #[test]
    fn parse_pages_defaults_to_all_limited() {
        assert_eq!(parse_pages(None, 5, 30).unwrap(), vec![0, 1, 2, 3, 4]);
        assert_eq!(parse_pages(None, 40, 30).unwrap().len(), 30);
        assert_eq!(parse_pages(None, 0, 30).unwrap_err().status, Code::BAD_REQUEST);
    }

    #[test]
    fn parse_pages_parses_and_validates() {
        assert_eq!(parse_pages(Some("2, 1"), 5, 30).unwrap(), vec![0, 1]);
        assert_eq!(parse_pages(Some("3,3"), 5, 30).unwrap(), vec![2]);
        assert_eq!(parse_pages(Some("0"), 5, 30).unwrap_err().status, Code::BAD_REQUEST);
        assert_eq!(parse_pages(Some("6"), 5, 30).unwrap_err().status, Code::BAD_REQUEST);
        assert_eq!(parse_pages(Some("abc"), 5, 30).unwrap_err().status, Code::BAD_REQUEST);
        assert_eq!(parse_pages(Some(", ,"), 5, 30).unwrap_err().status, Code::BAD_REQUEST);
        let e = parse_pages(Some("1,2,3,4,5,6,7"), 10, 5).unwrap_err();
        assert_eq!(e.status, Code::BAD_REQUEST);
        assert!(e.message.contains("DOCWORKS_MAX_PAGES"));
    }

    #[test]
    fn parse_image_format_accepts_and_rejects() {
        assert_eq!(parse_image_format("JPG").unwrap(), FileKind::Jpg);
        assert_eq!(parse_image_format("jpeg").unwrap(), FileKind::Jpg);
        assert_eq!(parse_image_format("png").unwrap(), FileKind::Png);
        assert_eq!(parse_image_format("bmp").unwrap(), FileKind::Bmp);
        let e = parse_image_format("gif").unwrap_err();
        assert_eq!(e.status, Code::BAD_REQUEST);
    }

    #[test]
    fn content_type_maps_all_kinds() {
        assert_eq!(content_type(FileKind::Jpg), "image/jpeg");
        assert_eq!(content_type(FileKind::Png), "image/png");
        assert_eq!(content_type(FileKind::Bmp), "image/bmp");
        assert_eq!(content_type(FileKind::Pdf), "application/pdf");
        assert!(content_type(FileKind::Md).starts_with("text/markdown"));
        assert_eq!(
            content_type(FileKind::Docx),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        );
    }

    #[test]
    fn root_and_health_respond() {
        let app = app();
        let (status, bytes, _) = get(&app, "/");
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["name"], "docworks");
        assert!(!v["endpoints"].as_array().unwrap().is_empty());

        let (status, bytes, _) = get(&app, "/health");
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["status"], "ok");
        assert_eq!(v["service"], "docworks");
        assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
        // Without the `gpu` feature the pool always runs on CPU.
        // Без фичи `gpu` пул всегда работает на CPU.
        assert_eq!(v["ocr_backend"], "CPU");
        assert_eq!(v["ocr_pool_size"], 1);
    }

    #[test]
    fn traversal_path_is_rejected_with_json_error() {
        let app = app();
        let (status, bytes, _) = post_json(&app, "/pdf/to-image", r#"{"file":"../../x"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(v.get("error").is_some());
    }

    #[test]
    fn pdf_to_image_renders_and_resizes() {
        let app = app_with_root(fixtures_root());
        // Default: full-size jpg
        // по умолчанию: jpg в полном размере
        let (status, bytes, ct) = post_json(
            &app,
            "/pdf/to-image",
            r#"{"file":"sample_invoice.pdf"}"#,
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "image/jpeg");
        assert!(bytes.len() > 1000);

        // Explicit format + reduced size
        // явный формат + уменьшенный размер
        let (status, _bytes, ct) = post_json(
            &app,
            "/pdf/to-image",
            r#"{"file":"sample_invoice.pdf","format":"png","width":80}"#,
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "image/png");

        // Invalid page
        // невалидная страница
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-image",
            r#"{"file":"sample_invoice.pdf","npage":99}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("error"));

        // Zero is rejected (page numbering in the API starts at 1)
        // ноль не принимается (нумерация страниц в API — с 1)
        let (status, _, _) = post_json(
            &app,
            "/pdf/to-image",
            r#"{"file":"sample_invoice.pdf","npage":0}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);

        // Disallowed format
        // недопустимый формат
        let (status, _, _) = post_json(
            &app,
            "/pdf/to-image",
            r#"{"file":"sample_invoice.pdf","format":"gif"}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);

        // Missing file
        // отсутствующий файл
        let (status, _, _) = post_json(&app, "/pdf/to-image", r#"{"file":"nope.pdf"}"#);
        assert_eq!(status, Code::NOT_FOUND);

        // Wrong file type
        // неверный тип файла
        let (status, _, _) = post_json(
            &app,
            "/pdf/to-image",
            r#"{"file":"sample_invoice.png"}"#,
        );
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
    }

    #[test]
    fn image_resize_endpoint() {
        let app = app_with_root(fixtures_root());
        let (status, bytes, ct) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"sample_invoice.png","width":60,"format":"bmp","quality":90}"#,
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "image/bmp");
        assert!(!bytes.is_empty());

        // format not set → the input type is kept (png in, png out)
        // формат не задан → сохраняется тип ввода (png на входе, png на выходе)
        let (status, bytes, ct) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"sample_invoice.png","width":60}"#,
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "image/png");
        assert!(!bytes.is_empty());

        // width and height not set → 400
        // размеры не заданы → 400
        let (status, _, _) = post_json(&app, "/image/resize", r#"{"file":"sample_invoice.png"}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // input is not an image → 415
        // ввод не изображение → 415
        let (status, _, _) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"sample_invoice.pdf","width":10}"#,
        );
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);

        // unknown output format → 400
        // неизвестный формат вывода → 400
        let (status, _, _) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"sample_invoice.png","width":10,"format":"gif"}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);

        // missing file → 404
        // отсутствующий файл → 404
        let (status, _, _) = post_json(&app, "/image/resize", r#"{"file":"ghost.png","width":10}"#);
        assert_eq!(status, Code::NOT_FOUND);
    }

    #[test]
    fn image_resize_keep_ratio() {
        let app = app_with_root(fixtures_root());

        // Original fixture dimensions — used to verify the aspect ratio.
        // Исходные размеры фикстуры — для проверки соотношения сторон.
        let src = std::fs::read(fixtures_root().join("sample_invoice.png")).unwrap();
        let (ow, oh) = (image::decode(&src, FileKind::Png).unwrap().width() as f64,
                        image::decode(&src, FileKind::Png).unwrap().height() as f64);

        // keep_ratio=true + both dimensions → fits the 60x60 box, aspect ratio preserved
        // keep_ratio=true + оба размера → вписывается в рамку 60x60, пропорции сохранены
        let (status, bytes, ct) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"sample_invoice.png","width":60,"height":60,"keep_ratio":true,"format":"bmp"}"#,
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "image/bmp");
        let (tw, th) = {
            let d = image::decode(&bytes, FileKind::Bmp).unwrap();
            (d.width() as f64, d.height() as f64)
        };
        assert!(tw <= 60.0 && th <= 60.0, "must be within the 60x60 box, got {}x{}", tw, th);
        assert!(
            (tw / ow - th / oh).abs() < 0.01,
            "aspect ratio must be preserved: {}x{} against original {}x{}",
            tw, th, ow, oh
        );

        // default (flag omitted) — keep_ratio=true
        // по умолчанию (флаг опущен) — keep_ratio=true
        let (status, bytes, _) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"sample_invoice.png","width":60,"height":60,"format":"bmp"}"#,
        );
        assert_eq!(status, Code::OK);
        let d = image::decode(&bytes, FileKind::Bmp).unwrap();
        assert!(d.width() as u32 <= 60 && d.height() as u32 <= 60);

        // keep_ratio=false → exact 60x60
        // keep_ratio=false → точные 60x60
        let (status, bytes, _) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"sample_invoice.png","width":60,"height":60,"keep_ratio":false,"format":"bmp"}"#,
        );
        assert_eq!(status, Code::OK);
        let d = image::decode(&bytes, FileKind::Bmp).unwrap();
        assert_eq!(d.dimensions(), (60, 60));
    }

    #[test]
    fn images_to_pdf_endpoint() {
        let app = app_with_root(fixtures_root());
        let (status, bytes, ct) = post_json(
            &app,
            "/images/to-pdf",
            r#"{"files":"sample_invoice.png","pagesize":"a4","margin":5}"#,
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "application/pdf");
        assert!(bytes.starts_with(b"%PDF"));

        // comma-separated multi-file form (two pages)
        // многострочная форма через запятую (две страницы)
        let (status, bytes, _) = post_json(
            &app,
            "/images/to-pdf",
            r#"{"files":"sample_invoice.png,sample_invoice.png"}"#,
        );
        assert_eq!(status, Code::OK);
        assert!(bytes.starts_with(b"%PDF"));

        // empty file list → 400
        // пустой список файлов → 400
        let (status, _, _) = post_json(&app, "/images/to-pdf", r#"{}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // invalid page size → 400
        // некорректный размер страницы → 400
        let (status, _, _) = post_json(
            &app,
            "/images/to-pdf",
            r#"{"files":"sample_invoice.png","pagesize":"a3"}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);

        // input is not an image → 415
        // вход не изображение → 415
        let (status, _, _) = post_json(&app, "/images/to-pdf", r#"{"files":"sample_invoice.pdf"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
    }

    #[test]
    fn markdown_to_pdf_endpoint() {
        let app = app_with_root(PathBuf::from("."));
        let (status, bytes, ct) = post_json(
            &app,
            "/markdown/to-pdf",
            r##"{"text":"# Hello\n\nworld text","pagesize":"letter","margin":12}"##,
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "application/pdf");
        assert!(bytes.starts_with(b"%PDF"));

        // source — file (a committed fixture, not a volatile user file)
        // источник — файл (закоммиченная фикстура, а не временный файл пользователя)
        let (status, _, _) = post_json(
            &app,
            "/markdown/to-pdf",
            r#"{"file":"tests/fixtures/to_pdf.md"}"#,
        );
        assert_eq!(status, Code::OK);

        // neither text nor file present → 400
        // нет ни text, ни file → 400
        let (status, _, _) = post_json(&app, "/markdown/to-pdf", r#"{}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // empty text → 400
        // пустой текст → 400
        let (status, _, _) = post_json(&app, "/markdown/to-pdf", r#"{"text":"  "}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // file is not markdown → 415
        // файл не markdown → 415
        let (status, _, _) = post_json(
            &app,
            "/markdown/to-pdf",
            r#"{"file":"tests/fixtures/sample_invoice.pdf"}"#,
        );
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);

        // invalid page size → 400
        // некорректный размер страницы → 400
        let (status, _, _) = post_json(
            &app,
            "/markdown/to-pdf",
            r#"{"text":"x","pagesize":"a3"}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);
    }

    /// `/docx/to-text` and `/docx/to-markdown`: headings, styles, lists,
    /// tables and links render correctly; legacy `.doc` and corrupt input → 415.
    ///
    /// `/docx/to-text` и `/docx/to-markdown`: заголовки, стили, списки,
    /// таблицы и ссылки рендерятся корректно; устаревший `.doc` и битый ввод → 415.
    #[test]
    fn docx_conversion_endpoints() {
        let app = app_pool_zero(fixtures_root());

        // ── /docx/to-text: input — file ──
        // ── /docx/to-text: вход — файл ──
        let (status, bytes, ct) = post_json(&app, "/docx/to-text", r#"{"file":"sample.docx"}"#);
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "text/plain; charset=utf-8");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(text.contains("Годовой отчёт"), "heading missing: {text}");
        assert!(text.contains("Обычный текст, жирный, курсив, зачёркнутый."), "{text}");
        assert!(text.contains("• Первый пункт"), "list marker missing: {text}");
        assert!(text.contains("[внешняя ссылка](https://example.com/otchet)"), "link: {text}");
        assert!(text.contains("А1\tБ1"), "table row: {text}");

        // base64 input yields an identical result
        // base64-вход даёт идентичный результат
        let (status, dbytes, _) = post_json(
            &app,
            "/docx/to-text",
            &format!(r#"{{"data":"{}"}}"#, b64_fixture("sample.docx")),
        );
        assert_eq!(status, Code::OK);
        assert_eq!(dbytes, bytes);

        // legacy binary .doc → 415 with a hint to re-save
        // устаревший бинарный .doc → 415 с подсказкой пересохранить
        let (status, bytes, _) = post_json(&app, "/docx/to-text", r#"{"file":"legacy.doc"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(
            String::from_utf8_lossy(&bytes).contains("legacy binary .doc files are not supported"),
            "message: {bytes:?}"
        );

        // file that is not a zip archive → passes read_file (unknown extension),
        // the ZIP-header check emits 415
        // файл, не являющийся zip-архивом → проходит read_file (неизвестное расширение),
        // 415 выдаёт проверка ZIP-заголовка
        let (status, bytes, _) = post_json(&app, "/docx/to-text", r#"{"file":"notes.txt"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(
            String::from_utf8_lossy(&bytes).contains("ZIP header expected"),
            "message: {bytes:?}"
        );

        // truncated zip → 415
        // усечённый zip → 415
        let (status, bytes, _) = post_json(&app, "/docx/to-text", r#"{"file":"bad.docx"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(
            String::from_utf8_lossy(&bytes).contains("could not read the ZIP archive"),
            "message: {bytes:?}"
        );

        // zip without 'word/document.xml' → 415
        // zip без 'word/document.xml' → 415
        let (status, bytes, _) = post_json(&app, "/docx/to-text", r#"{"file":"not_a_docx.docx"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(
            String::from_utf8_lossy(&bytes).contains("no 'word/document.xml'"),
            "message: {bytes:?}"
        );

        // data is not a zip at all → 415
        // data вообще не zip → 415
        let (status, bytes, _) = post_json(
            &app,
            "/docx/to-text",
            &format!(r#"{{"data":"{}"}}"#, b64_bytes(b"this is not a zip")),
        );
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(
            String::from_utf8_lossy(&bytes).contains("ZIP header expected"),
            "message: {bytes:?}"
        );

        // neither file nor data → 400
        // нет ни file, ни data → 400
        let (status, _, _) = post_json(&app, "/docx/to-text", r#"{}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // both file and data set → 400
        // заданы и file, и data → 400
        let (status, _, _) = post_json(
            &app,
            "/docx/to-text",
            r#"{"file":"sample.docx","data":"AQID"}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);

        // ── /docx/to-markdown: input — file ──
        // ── /docx/to-markdown: вход — файл ──
        let (status, bytes, ct) = post_json(&app, "/docx/to-markdown", r#"{"file":"sample.docx"}"#);
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "text/markdown; charset=utf-8");
        let md = String::from_utf8_lossy(&bytes).into_owned();
        assert!(md.contains("# Годовой отчёт"), "Title → h1: {md}");
        assert!(md.contains("# Сводка"), "Heading1 → h1: {md}");
        assert!(md.contains("## Детали"), "Heading2 → h2: {md}");
        assert!(md.contains("**жирный**"), "bold: {md}");
        assert!(md.contains("*курсив*"), "italic: {md}");
        assert!(md.contains("~~зачёркнутый~~"), "strikethrough: {md}");
        assert!(md.contains("- Первый пункт"), "list: {md}");
        assert!(
            md.contains("[внешняя ссылка](https://example.com/otchet)"),
            "link: {md}"
        );
        assert!(md.contains("| А1 | Б1 |"), "table: {md}");
        assert!(md.contains("| --- | --- |"), "table separator: {md}");
        assert!(md.ends_with('\n'), "a single trailing newline: {md:?}");

        // base64 input yields an identical result
        // base64-вход даёт идентичный результат
        let (status, mbytes, _) = post_json(
            &app,
            "/docx/to-markdown",
            &format!(r#"{{"data":"{}"}}"#, b64_fixture("sample.docx")),
        );
        assert_eq!(status, Code::OK);
        assert_eq!(mbytes, bytes);
    }

    #[test]
    fn ocr_endpoint_on_image_and_pdf() {
        let app = app_with_root(fixtures_root());

        // input — image
        // вход — изображение
        let (status, bytes, ct) = post_json(&app, "/ocr", r#"{"file":"sample_invoice.png"}"#);
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "application/json");
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 1);
        assert!(v["text"].is_string());
        assert!(v["duration_ms"].is_u64(), "duration_ms must be a non-negative integer");

        // PDF input with an explicit page selection
        // PDF-вход с явным выбором страницы
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"sample_invoice.pdf","pages":"1"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 1);
        assert!(v["duration_ms"].is_u64());

        // invalid page → 400
        // невалидная страница → 400
        let (status, _, _) = post_json(&app, "/ocr", r#"{"file":"sample_invoice.pdf","pages":"99"}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // missing file → 404
        // отсутствующий файл → 404
        let (status, _, _) = post_json(&app, "/ocr", r#"{"file":"ghost.png"}"#);
        assert_eq!(status, Code::NOT_FOUND);

        // unsupported type inside the root → 415
        // неподдерживаемый тип внутри корня → 415
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"notes.txt"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(String::from_utf8_lossy(&bytes).contains("error"));

        // unsupported type outside the root → 400
        // неподдерживаемый тип за пределами корня → 400
        let (status, _, _) = post_json(&app, "/ocr", r#"{"file":"../PLAN.md"}"#);
        assert_eq!(status, Code::BAD_REQUEST, "PLAN.md is outside the fixtures root directory");

        // empty image → 200 with empty text (empty-result branch)
        // пустое изображение → 200 с пустым текстом (ветка пустого результата)
        ensure_blank_png();
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"blank.png"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["text"], "");
        assert_eq!(v["pages"], 1);
    }

    // ── /barcode/read ───────────────────────────────────────────────────────

    /// Decode the image fixtures and pin the response shape.
    ///
    /// Распознавание фикстур-изображений и закреплённая форма ответа.
    #[test]
    fn barcode_read_decodes_fixtures() {
        let app = app_pool_zero(fixtures_root());

        // QR image → 200, one code, page 1.
        // QR-изображение → 200, один код, страница 1.
        let (status, bytes, ct) = post_json(&app, "/barcode/read", r#"{"file":"barcode_qr.png"}"#);
        assert_eq!(status, Code::OK);
        assert!(ct.starts_with("application/json"), "ct={ct}");
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 1);
        assert!(v["duration_ms"].is_u64());
        let codes = v["barcodes"].as_array().expect("barcodes is a list");
        assert!(!codes.is_empty(), "QR fixture must decode");
        let qr = codes.iter().find(|c| c["type"] == "qr").expect("a QR code is present");
        assert_eq!(qr["value"], "https://docworks.local/barcode");
        assert_eq!(qr["page"], 1);

        // EAN-13 with an explicit format filter.
        // EAN-13 с явным фильтром форматов.
        let (status, bytes, _) =
            post_json(&app, "/barcode/read", r#"{"file":"barcode_ean13.png","formats":"ean13"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let codes = v["barcodes"].as_array().expect("barcodes is a list");
        let ean = codes.iter().find(|c| c["type"] == "ean13").expect("EAN-13 present");
        // The fixture encodes "200000000000" + its check digit (…008): 13 digits
        // total, leading "200000000000".
        // Фикстура кодирует "200000000000" + контрольную цифру (…008): всего 13
        // цифр, стартом "200000000000".
        let ean_val = ean["value"].as_str().expect("value is a string");
        assert_eq!(ean_val.len(), 13);
        assert!(ean_val.starts_with("200000000000"), "got {ean_val}");

        // Code-128 → decodes; the payload is "DOCWORKS-128".
        // Code-128 → распознаётся; данные "DOCWORKS-128".
        let (status, bytes, _) =
            post_json(&app, "/barcode/read", r#"{"file":"barcode_code128.png"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let codes = v["barcodes"].as_array().expect("barcodes is a list");
        let c128 = codes.iter().find(|c| c["type"] == "code128").expect("Code-128 present");
        assert_eq!(c128["value"], "DOCWORKS-128");
    }

    /// PDF input: the QR code is embedded on page 2, so the reported page is 2;
    /// restricting to page 1 (no code) yields an empty list.
    ///
    /// PDF-вход: QR-код вшит на 2-ю страницу, поэтому страница — 2; сужение
    /// до 1-й (кодов нет) даёт пустой список.
    #[test]
    fn barcode_read_pdf_reports_page() {
        let app = app_pool_zero(fixtures_root());

        let (status, bytes, _) = post_json(&app, "/barcode/read", r#"{"file":"barcode_sample.pdf"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 2);
        let codes = v["barcodes"].as_array().expect("barcodes is a list");
        let qr = codes.iter().find(|c| c["type"] == "qr").expect("QR on page 2");
        assert_eq!(qr["value"], "https://docworks.local/page2");
        assert_eq!(qr["page"], 2);

        // Explicit page selection limits the scan to page 1 (no code there).
        // Явный выбор страницы сужает сканирование до 1-й (кодов на ней нет).
        let (status, bytes, _) = post_json(&app, "/barcode/read", r#"{"file":"barcode_sample.pdf","pages":"1"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 1);
        assert!(v["barcodes"].as_array().unwrap().is_empty());
    }

    /// The `formats` filter suppresses other symbologies; a base64 `data` body
    /// is decoded like a `file`.
    ///
    /// Фильтр `formats` подавляет другие символы; base64-поле `data`
    /// декодируется как `file`.
    #[test]
    fn barcode_read_format_filter_and_data_input() {
        let app = app_pool_zero(fixtures_root());

        // Enabling only QR must leave a Code-128 image empty.
        // Включение только QR оставляет Code-128 пустым.
        let (status, bytes, _) =
            post_json(&app, "/barcode/read", r#"{"file":"barcode_code128.png","formats":"qr"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(
            v["barcodes"].as_array().unwrap().is_empty(),
            "QR filter must hide Code-128"
        );

        // The same QR image via a base64 `data` body.
        // То же QR-изображение через base64-поле `data`.
        let body = format!(r#"{{"data":"{}"}}"#, b64_fixture("barcode_qr.png"));
        let (status, bytes, _) = post_json(&app, "/barcode/read", &body);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(v["barcodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["type"] == "qr"));

        // A PDF sent as base64 `data` is detected by its %PDF header: the QR
        // is embedded on page 2, so the reported page is 2.
        // PDF, отправленный как base64-поле `data`, распознаётся по заголовку
        // %PDF: QR вшит на 2-й странице, значит и страница — 2.
        let body = format!(r#"{{"data":"{}"}}"#, b64_fixture("barcode_sample.pdf"));
        let (status, bytes, _) = post_json(&app, "/barcode/read", &body);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 2);
        let codes = v["barcodes"].as_array().expect("barcodes is a list");
        let qr = codes.iter().find(|c| c["type"] == "qr").expect("QR on page 2");
        assert_eq!(qr["value"], "https://docworks.local/page2");
        assert_eq!(qr["page"], 2);
    }

    /// Input-validation and file errors for `/barcode/read`.
    ///
    /// Ошибки валидации и файла для `/barcode/read`.
    #[test]
    fn barcode_read_error_matrix() {
        let app = app_pool_zero(fixtures_root());

        // No input at all → 400.
        // Входа нет вообще → 400.
        let (status, _, _) = post_json(&app, "/barcode/read", r#"{}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // Unknown format token → 400, naming the token.
        // Неизвестный токен формата → 400 с указанием токена.
        let (status, bytes, _) =
            post_json(&app, "/barcode/read", r#"{"file":"barcode_qr.png","formats":"datamatrix"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("datamatrix"));

        // `pages` out of range → 400.
        // Страница вне диапазона → 400.
        let (status, _, _) =
            post_json(&app, "/barcode/read", r#"{"file":"barcode_sample.pdf","pages":"99"}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // `file` + `data` together → 400.
        // `file` + `data` вместе → 400.
        let body = format!(
            r#"{{"file":"barcode_qr.png","data":"{}"}}"#,
            b64_fixture("barcode_qr.png")
        );
        let (status, _, _) = post_json(&app, "/barcode/read", &body);
        assert_eq!(status, Code::BAD_REQUEST);

        // Missing file → 404.
        // Файл отсутствует → 404.
        let (status, _, _) = post_json(&app, "/barcode/read", r#"{"file":"ghost.png"}"#);
        assert_eq!(status, Code::NOT_FOUND);

        // Unsupported type inside the root → 415.
        // Неподдерживаемый тип внутри корня → 415.
        let (status, _, _) = post_json(&app, "/barcode/read", r#"{"file":"notes.txt"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);

        // Foreign (non-image, non-PDF) bytes in `data` → 415.
        // Чужие байты (не изображение, не PDF) в `data` → 415.
        let (status, _, _) = post_json(&app, "/barcode/read", r#"{"data":"bm90YW4gaW1hZ2U="}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);

        // Malformed JSON body → 400 with the standard JSON error shape.
        // Некорректное JSON-тело → 400 в стандартной JSON-форме ошибки.
        let (status, bytes, _) = post_json(&app, "/barcode/read", r#"{"file": "#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(
            String::from_utf8_lossy(&bytes).contains("error"),
            "the rejection must surface as the standard JSON error body"
        );

        // `pages` on a non-PDF input → 400.
        // `pages` для не-PDF входа → 400.
        let (status, bytes, _) =
            post_json(&app, "/barcode/read", r#"{"file":"barcode_qr.png","pages":"1"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("pages"));
    }

    #[test]
    fn ocr_pool_exhaustion_surfaces_as_error() {
        let mut cfg = Config::default();
        cfg.file_root = fixtures_root();
        // A pool of zero engines has nothing to hand out, so the handler must
        // propagate the pool's "busy" 503 error verbatim. (The real engine
        // is not initialized — the test is fast.)
        // Пул из нуля движков нечего выдать, поэтому хендлер обязан
        // пробросить 503-ошибку пула «занят» дословно. (Реальный движок
        // не инициализируется — тест быстрый.)
        let pool = OcrPool::new(Path::new("models"), 0).expect("initialize OCR pool");
        let pdfium = make_pdfium_in(vec![
            PathBuf::from("pdfium/bin/pdfium.dll"),
            PathBuf::from("pdfium.dll"),
        ]);
        let state = state_with(cfg, pool, pdfium);
        let app = build_app(state);

        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"sample_invoice.png"}"#);
        assert_eq!(status, Code::SERVICE_UNAVAILABLE);
        assert!(String::from_utf8_lossy(&bytes).contains("OCR pool exhausted (all engines busy)"));
    }

    #[test]
    fn make_pdfium_builds_a_working_instance() {
        // DOCWORKS_PDFIUM_PATH may or may not be set (a neighboring test may
        // point it at a non-file, which the search must skip).
        // Either way, the resulting instance must work.
        // make_pdfium() reads DOCWORKS_PDFIUM_PATH, so hold ENV_LOCK to
        // serialize with the test that writes it.
        // DOCWORKS_PDFIUM_PATH может быть задан, а может и нет (соседний тест
        // может указать его на нефайл, который поиск обязан пропустить).
        // В любом случае полученный экземпляр должен работать.
        // make_pdfium() читает DOCWORKS_PDFIUM_PATH, поэтому держим ENV_LOCK,
        // чтобы сериализоваться с тестом, который его записывает.
        let _env = ENV_LOCK.lock().unwrap();
        let p = make_pdfium();
        let bytes = std::fs::read("tests/fixtures/sample_invoice.pdf").unwrap();
        let doc = pdf::load_document(&p, &bytes).unwrap();
        assert!(pdf::page_count(&doc) >= 1);
    }

    #[test]
    fn make_pdfium_in_without_candidates_reuses_existing_bindings() {
        // First establish the process-global bindings, then
        // check that the no-candidates fallback returns a live instance
        // instead of panicking.
        // Сначала устанавливаем процессно-глобальные привязки, затем
        // проверяем, что fallback без кандидатов возвращает живой экземпляр,
        // а не паникует.
        let _p = make_pdfium_in(vec![PathBuf::from("pdfium/bin/pdfium.dll")]);
        let p = make_pdfium_in(Vec::new());
        let bytes = std::fs::read("tests/fixtures/sample_invoice.pdf").unwrap();
        let doc = pdf::load_document(&p, &bytes).unwrap();
        assert!(pdf::page_count(&doc) >= 1);
    }

    #[test]
    fn make_pdfium_skips_bad_pdfium_path_candidate() {
        // Point DOCWORKS_PDFIUM_PATH at a non-file: it must be ignored,
        // and the search must still succeed (covers the env-candidate branch).
        // The write is serialized by ENV_LOCK and cleaned up on the way out, so
        // the leaked value can never influence a neighbouring test.
        // Указываем DOCWORKS_PDFIUM_PATH на нефайл: его нужно проигнорировать,
        // и поиск должен всё равно пройти успешно (покрывает ветку кандидата из env).
        // Запись сериализована ENV_LOCK и убирается при выходе, чтобы
        // оставшееся значение не смогло повлиять на соседний тест.
        let _env = ENV_LOCK.lock().unwrap();
        reset_docworks_env();
        unsafe { std::env::set_var("DOCWORKS_PDFIUM_PATH", "tests/fixtures/not-a-dll") };
        let p = make_pdfium();
        let bytes = std::fs::read("tests/fixtures/sample_invoice.pdf").unwrap();
        let doc = pdf::load_document(&p, &bytes).unwrap();
        assert!(pdf::page_count(&doc) >= 1);
        reset_docworks_env();
    }

    /// Polls `/health` over raw TCP until the server answers healthy.
    ///
    /// Returns `Ok(())` on success or `Err(last observed state)`
    /// once the `deadline` has passed.
    ///
    /// Опрашивает `/health` по сырому TCP, пока сервер не ответит healthy.
    ///
    /// Возвращает `Ok(())` при успехе или `Err(последнее наблюдаемое состояние)`,
    /// когда `deadline` истёк.
    #[inline(never)]
    fn wait_healthy(port: u16, deadline: std::time::Instant) -> Result<(), String> {
        let mut last = String::from("server not reachable yet");
        loop {
            if let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                let _ = stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)));
                // A write failure simply means this response probe did not wait in time;
                // the next iteration retries (keeps the loop branch-free).
                // Сбой записи просто означает, что эта пробка ответа не дождалась;
                // следующая итерация повторяет попытку (держит цикл безветвистым).
                let _ = stream.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n");
                let mut buf = [0u8; 4096];
                if let Ok(n) = stream.read(&mut buf) {
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    if head.contains("200 OK") && head.contains("\"status\":\"ok\"") {
                        return Ok(());
                    }
                    last = head;
                }
            } else {
                last = "connection refused".to_string();
            }
            if std::time::Instant::now() > deadline {
                return Err(last);
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }

    #[test]
    fn wait_healthy_times_out_on_dead_port() {
        // Grab and release the port so nobody else holds it.
        // Забираем и освобождаем порт, чтобы никто другой его не держал.
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let last = wait_healthy(port, deadline).unwrap_err();
        assert!(!last.is_empty());
    }

    // Serializes the tests that rewrite process environment variables
    // (main reads env at startup, so parallel env writes would race
    // with it). Held across the entire body of each env-dependent test.
    // Сериализует тесты, переписывающие переменные окружения процесса
    // (main читает env при старте, поэтому параллельные записи в env гонялись бы
    // с ним). Держится на всё тело каждого env-зависимого теста.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Remove every `DOCWORKS_*` variable the service reads, so a test's
    /// outcome never depends on the ambient (operator) environment — a
    /// machine-level `DOCWORKS_API_KEY`, `DOCWORKS_ALLOW_PUBLIC_BIND`,
    /// `DOCWORKS_LOG_FILE`, etc. must not leak into a test. `remove_var` is
    /// `unsafe` on edition 2024, so this must be called while holding
    /// `ENV_LOCK`.
    ///
    /// Удаляет все переменные `DOCWORKS_*`, которые читает сервис, чтобы
    /// результат теста не зависел от внешнего (операторского) окружения —
    /// машинный `DOCWORKS_API_KEY`, `DOCWORKS_ALLOW_PUBLIC_BIND`,
    /// `DOCWORKS_LOG_FILE` и т. п. не должны просачиваться в тест.
    /// `remove_var` — `unsafe` в edition 2024, поэтому вызывать, держа `ENV_LOCK`.
    fn reset_docworks_env() {
        unsafe {
            for key in [
                "DOCWORKS_PORT",
                "DOCWORKS_FILE_ROOT",
                "DOCWORKS_FONTS_DIR",
                "DOCWORKS_OCR_MODELS_DIR",
                "DOCWORKS_OCR_POOL_SIZE",
                "DOCWORKS_MAX_PAGES",
                "DOCWORKS_PDF_RENDER_SCALE",
                "DOCWORKS_API_KEY",
                "DOCWORKS_ALLOW_PUBLIC_BIND",
                "DOCWORKS_PDFIUM_PATH",
                "DOCWORKS_LOG_FILE",
            ] {
                std::env::remove_var(key);
            }
        }
    }

    #[inline(never)]
    #[test]
    fn main_smoke_test_serves_health() {
        let _env = ENV_LOCK.lock().unwrap();
        // Pick a free port.
        // Выбираем свободный порт.
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();

        // Clear the ambient environment first, then set only what this test
        // needs, so an operator's DOCWORKS_API_KEY / ALLOW_PUBLIC_BIND / ...
        // cannot change how main() boots.
        // Сначала сбрасываем внешнее окружение, затем задаём только то, что
        // нужно этому тесту, чтобы DOCWORKS_API_KEY / ALLOW_PUBLIC_BIND / ...
        // оператора не меняли поведение main().
        reset_docworks_env();
        unsafe {
            std::env::set_var("DOCWORKS_PORT", port.to_string());
            std::env::set_var("DOCWORKS_FILE_ROOT", "tests/fixtures");
            std::env::set_var("DOCWORKS_FONTS_DIR", "fonts");
            std::env::set_var("DOCWORKS_OCR_MODELS_DIR", "models");
            std::env::set_var("DOCWORKS_OCR_POOL_SIZE", "1");
        }

        let handle = std::thread::spawn(|| {
            let _ = main();
        });

        // Poll /health over raw TCP until the server becomes ready.
        // Опрашиваем /health по сырому TCP, пока сервер не станет готов.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(240);
        assert!(
            wait_healthy(port, deadline).is_ok(),
            "docworks never became healthy"
        );

        // Ask the server to shut down gracefully and wait for main() to finish.
        // Просим сервер завершиться штатно и ждём, пока main() доделает.
        SHUTDOWN.store(true, std::sync::atomic::Ordering::SeqCst);
        handle.join().expect("main thread must not panic");
    }

    /// A fake server that answers the first probe with an unhealthy body
    /// and then goes away: covers the "read a response, but it is not 200/ok"
    /// path (later probes hit the closed port).
    ///
    /// Фейковый сервер, отвечающий на первую пробу не-healthy телом,
    /// а затем уходящий: покрывает путь «прочитать ответ, но это не 200/ok»
    /// (позднейшие пробы упираются в закрытый порт).
    #[test]
    fn wait_healthy_rejects_unhealthy_response() {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::thread::spawn(move || {
            let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
            let mut stream = listener.accept().unwrap().0;
            // Read the probe request before answering. If the connection is closed
            // with unread data still in the buffer, the OS sends RST instead of FIN,
            // which may reset the probe mid-read and skip the "non-200 body"
            // path checked here. Reading makes the close a clean FIN, and the
            // probe reliably reads our 503 body.
            // Считываем запрос пробы до ответа. Если закрыть соединение,
            // оставив неотчитанные данные в буфере, ОС отправит RST вместо FIN,
            // что может сбросить пробу посреди чтения и пропустить путь
            // «не-200 тело», проверяемый здесь. Считывание делает закрытие
            // чистым FIN, и проба надёжно считывает наше тело 503.
            let mut sink = [0u8; 4096];
            let _ = stream.read(&mut sink);
            let _ = stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\n\r\n");
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(800);
        assert!(wait_healthy(port, deadline).is_err());
    }

    /// A fake server that accepts the connection but never answers:
    /// the probe read hits its 5 s timeout (the read `Err` branch).
    ///
    /// Фейковый сервер, принимающий соединение, но никогда не отвечающий:
    /// чтение пробы упирается в её таймаут 5 с (ветка `Err` при чтении).
    #[test]
    fn wait_healthy_rejects_unresponsive_server() {
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::thread::spawn(move || {
            let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
            // Keep the accepted connection open without reading or writing
            // until the process exits.
            // Держим принятое соединение открытым без чтения и записи,
            // пока процесс не завершится.
            let stream = listener.accept().unwrap().0;
            std::thread::sleep(std::time::Duration::from_secs(8));
            drop(stream);
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(7);
        assert!(wait_healthy(port, deadline).is_err());
    }

    // ── Json body: one bad-body test per parameter type ─────────────
    // The `Err(rej)` branch of each handler requires its own failed parse
    // to be covered (different monomorphizations of `Result<Json<T>, _>`).
    // ── тело Json: один тест битого тела на каждый тип параметра ─────────────
    // Ветка `Err(rej)` каждого хендлера требует своего собственного упавшего
    // разбора, чтобы быть покрытой (разные монаморфизации `Result<Json<T>, _>`).

    #[test]
    fn pdf_to_image_rejects_bad_width_param() {
        let app = app_pool_zero(fixtures_root());
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-image",
            r#"{"file":"sample_invoice.pdf","width":"abc"}"#,
        );
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
    }

    #[test]
    fn image_resize_rejects_bad_width_param() {
        let app = app_pool_zero(fixtures_root());
        let (status, bytes, _) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"blank.png","width":"abc"}"#,
        );
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
    }

    #[test]
    fn images_to_pdf_rejects_bad_margin_param() {
        let app = app_pool_zero(fixtures_root());
        let (status, bytes, _) = post_json(
            &app,
            "/images/to-pdf",
            r#"{"files":"blank.png","margin":"abc"}"#,
        );
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
    }

    #[test]
    fn markdown_to_pdf_rejects_bad_margin_param() {
        let app = app_pool_zero(fixtures_root());
        let (status, bytes, _) = post_json(
            &app,
            "/markdown/to-pdf",
            r#"{"text":"x","margin":"abc"}"#,
        );
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
    }

    #[test]
    fn ocr_rejects_bad_body() {
        let app = app_pool_zero(fixtures_root());
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"data":123}"#);
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
    }

    #[test]
    fn docx_endpoints_reject_bad_body() {
        let app = app_pool_zero(fixtures_root());
        for path in ["/docx/to-text", "/docx/to-markdown"] {
            let (status, bytes, _) = post_json(&app, path, r#"{"file":123}"#);
            assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
            assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
        }
    }

    // ── corrupted/invalid input fixtures → JSON 400 ───────────────────

    #[test]
    fn corrupt_inputs_are_rejected_with_json_errors() {
        let app = app_pool_zero(fixtures_root());

        // Junk in the PDF → 400 when opening the document (pdf.to-image path).
        // Хлам в PDF → 400 при открытии документа (путь pdf.to-image).
        let (status, bytes, _) = post_json(&app, "/pdf/to-image", r#"{"file":"bad.pdf"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to open PDF"));

        // Junk in the PDF → 400 when opening the document (ocr path).
        // Хлам в PDF → 400 при открытии документа (путь ocr).
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"bad.pdf"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to open PDF"));

        // Corrupted image → 400 on decode (ocr path).
        // Повреждённое изображение → 400 при декодировании (путь ocr).
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"corrupt.png"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to decode image"));

        // Corrupted image → 400 on decode (resize path).
        // Повреждённое изображение → 400 при декодировании (путь resize).
        let (status, bytes, _) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"corrupt.png","width":10}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to decode image"));

        // Invalid UTF-8 in markdown → 400.
        // Неверный UTF-8 в markdown → 400.
        let (status, bytes, _) = post_json(&app, "/markdown/to-pdf", r#"{"file":"bad_utf8.md"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("markdown file is not valid UTF-8"));
    }

    /// `broken_scan.pdf` carries a valid `%PDF` header but fails to parse, so it
    /// must be reported explicitly as **corrupted** (not with the generic
    /// "failed to open PDF") across the properties, PDF→image and OCR endpoints.
    ///
    /// `broken_scan.pdf` несёт корректный заголовок `%PDF`, но не разбирается:
    /// он обязан сообщаться явно как **повреждённый** (а не общей ошибкой
    /// «failed to open PDF») на эндпоинтах свойств, PDF→изображения и OCR.
    #[test]
    fn broken_scan_is_reported_as_corrupted() {
        let app = app_pool_zero(fixtures_root());

        for path in ["/pdf/info", "/pdf/to-image", "/pdf/to-images", "/ocr"] {
            let (status, bytes, _) = post_json(&app, path, r#"{"file":"broken_scan.pdf"}"#);
            assert_eq!(status, Code::BAD_REQUEST, "endpoint {path}");
            let body = String::from_utf8_lossy(&bytes).into_owned();
            assert!(body.contains("повреждён"), "endpoint {path}: {body}");
            assert!(body.contains("file is corrupted"), "endpoint {path}: {body}");
            assert!(!body.contains("failed to open PDF"), "endpoint {path}: {body}");
        }
    }

    /// Request bodies larger than axum's default 2 MiB limit must reach the
    /// handlers: the documented behavior is **no body size limit** (a 413 with
    /// an empty body broke the web UI's upload of real PDFs and left the user
    /// with "Failed to fetch", looking like a broken service). So a large
    /// `/temp/upload` must succeed, and a large `data` post must produce a
    /// JSON handler error (corrupted PDF), not a 413.
    ///
    /// Тела запросов крупнее дефолтного лимита axum в 2 МБ должны доходить
    /// до хендлеров: задокументировано **отсутствие лимита на тело**
    /// (413 с пустым телом ломал загрузку в веб-интерфейсе и выглядело как
    /// «сервис не отвечает»). Поэтому крупный `/temp/upload` обязан
    /// пройти, а крупный post с `data` — отдать JSON-ошибку хендлера
    /// (повреждённый PDF), а не 413.
    #[test]
    fn request_bodies_larger_than_two_mib_are_accepted() {
        let root = isolated_root("big-body");
        let app = app_pool_zero(root.clone());

        // `broken_scan.pdf` is 2 276 540 bytes → 3 035 388 in base64: it
        // exceeds the old 2 MiB default limit. (Its conversion result is
        // pinned by `broken_scan_is_reported_as_corrupted`.)
        // `broken_scan.pdf` — 2 276 540 байта → 3 035 388 в base64:
        // превышает старый дефолтный лимит 2 МБ. (Итог его конвертации
        // закреплён тестом `broken_scan_is_reported_as_corrupted`.)
        let big_b64 = b64_fixture("broken_scan.pdf");
        assert!(
            big_b64.len() > 2 * 1024 * 1024,
            "fixture base64 must exceed the old default limit"
        );
        let original = std::fs::read(fixtures_root().join("broken_scan.pdf")).unwrap();

        // Large upload → 200 + the file is stored intact (was 413 + empty body).
        // Крупная загрузка → 200 + файл сохранён в точности (раньше 413 + пустое тело).
        let (status, bytes, ct) = post_json(
            &app,
            "/temp/upload",
            &format!(r#"{{"data":"{big_b64}"}}"#),
        );
        assert_eq!(status, Code::OK, "body was: {}", String::from_utf8_lossy(&bytes));
        assert_eq!(ct, "application/json");
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        let stored = std::fs::read(root.join(&name)).unwrap();
        assert_eq!(stored, original, "stored bytes must match the input");

        // Large `data` post reaches the handler: a JSON 400 (corrupted PDF),
        // never a 413 with an empty body.
        // Крупный post с `data` доходит до хендлера: JSON 400 (повреждённый
        // PDF), никогда не 413 с пустым телом.
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-image",
            &format!(r#"{{"data":"{big_b64}"}}"#),
        );
        assert_ne!(status, Code::PAYLOAD_TOO_LARGE, "must not be a 413");
        assert_eq!(status, Code::BAD_REQUEST, "body was: {}", String::from_utf8_lossy(&bytes));
        let body = String::from_utf8_lossy(&bytes).into_owned();
        assert!(!body.is_empty(), "the error body must not be empty");
        assert!(body.contains("\"error\""), "must be a JSON error: {body}");
        assert!(body.contains("повреждён"), "must name the corrupted file: {body}");
    }

    /// Missing input files must yield 404 (the `?` operator over
    /// `files::resolve_path` in the images-to-pdf and markdown handlers).
    ///
    /// Отсутствующие входные файлы должны давать 404 (оператор `?` над
    /// `files::resolve_path` в хендлерах images-to-pdf и markdown).
    #[test]
    fn missing_input_files_are_rejected_with_not_found() {
        let app = app_pool_zero(fixtures_root());

        let (status, bytes, _) = post_json(&app, "/images/to-pdf", r#"{"files":"missing.png"}"#);
        assert_eq!(status, Code::NOT_FOUND);
        assert!(String::from_utf8_lossy(&bytes).contains("not found"));

        let (status, bytes, _) = post_json(
            &app,
            "/markdown/to-pdf",
            r#"{"file":"definitely-missing.md"}"#,
        );
        assert_eq!(status, Code::NOT_FOUND);
        assert!(
            String::from_utf8_lossy(&bytes)
                .contains("not found")
        );
    }

    /// A file that exists but cannot be decoded must yield 400 (the `?`
    /// operator over `image::decode` in the images-to-pdf handler).
    ///
    /// Файл, существующий, но не декодируемый, должен давать 400 (оператор
    /// `?` над `image::decode` в хендлере images-to-pdf).
    #[test]
    fn images_to_pdf_rejects_undecodable_image() {
        let app = app_pool_zero(fixtures_root());
        let (status, bytes, _) = post_json(&app, "/images/to-pdf", r#"{"files":"corrupt.png"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to decode image"));
    }

    // ── Windows sharing violation → 500 (the read_file io-error branch) ───────

    #[cfg(windows)]
    #[test]
    fn sharing_violation_surfaces_as_internal_error() {
        use std::os::windows::fs::OpenOptionsExt;
        ensure_locked_png();
        let path = Path::new("tests/fixtures/locked.png");
        // Hold an exclusive handle (no sharing flags): any concurrent
        // open of the same file fails with a sharing violation.
        // Держим эксклюзивный хэндл (без флагов шаринга): любое конкурентное
        // открытие того же файла завершается нарушением шаринга.
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .expect("acquire the exclusive handle");

        let app = app_pool_zero(fixtures_root());

        let (status, bytes, _) = post_json(&app, "/image/resize", r#"{"file":"locked.png","width":10}"#);
        assert_eq!(status, Code::INTERNAL_SERVER_ERROR);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to read"));

        let (status, bytes, _) = post_json(&app, "/images/to-pdf", r#"{"files":"locked.png"}"#);
        assert_eq!(status, Code::INTERNAL_SERVER_ERROR);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to read"));

        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"locked.png"}"#);
        assert_eq!(status, Code::INTERNAL_SERVER_ERROR);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to read"));

        drop(locked);
    }

    // ── poisoned OCR pool → 500 in the handler ──────────────────────────────
    // — отравленный пул OCR → 500 в хендлере

    #[test]
    fn poisoned_pool_surfaces_as_internal_error() {
        let pool = OcrPool::new(Path::new("models"), 0).expect("initialize OCR pool");
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.poison_for_tests();
        }));
        assert!(panicked.is_err(), "poisoning panic expected");

        ensure_blank_png();
        let mut cfg = Config::default();
        cfg.file_root = fixtures_root();
        let pdfium = make_pdfium_in(vec![
            PathBuf::from("pdfium/bin/pdfium.dll"),
            PathBuf::from("pdfium.dll"),
        ]);
        let app = build_app(state_with(cfg, pool, pdfium));

        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"blank.png"}"#);
        assert_eq!(status, Code::INTERNAL_SERVER_ERROR);
        assert!(String::from_utf8_lossy(&bytes).contains("OCR pool is poisoned"));
    }

    // ── collecting the pdfium candidate list (a pure function) ──────────────
    // ── сбор списка кандидатов pdfium (чистая функция) ──────────────────────

    #[test]
    fn pdfium_candidates_builds_expected_list() {
        let _env = ENV_LOCK.lock().unwrap();
        unsafe {
            std::env::set_var("DOCWORKS_PDFIUM_PATH", "custom/pdfium.dll");
        }
        let with_env = pdfium_candidates(None);
        unsafe {
            std::env::remove_var("DOCWORKS_PDFIUM_PATH");
        }
        let without_env = pdfium_candidates(None);

        assert_eq!(
            with_env,
            vec![
                PathBuf::from("custom/pdfium.dll"),
                PathBuf::from("pdfium/bin/pdfium.dll"),
                PathBuf::from("pdfium.dll"),
            ]
        );
        assert_eq!(
            without_env,
            vec![PathBuf::from("pdfium/bin/pdfium.dll"), PathBuf::from("pdfium.dll")]
        );

        let with_dir = pdfium_candidates(Some(PathBuf::from("bin-dir")));
        assert_eq!(with_dir.len(), 4);
        assert_eq!(with_dir[2], PathBuf::from("bin-dir/pdfium.dll"));
        assert_eq!(
            with_dir[3],
            PathBuf::from("bin-dir/pdfium/bin/pdfium.dll")
        );
    }

    // ── build_state error paths ─────────────────────────────────────────────
    // ── пути ошибки build_state ─────────────────────────────────────────────

    /// Write three junk files into the models dir so that `has_models`/`build_initialize_config`
    /// pass, while the engine itself fails to initialize.
    ///
    /// Пишем три файла-хлама в модели, чтобы `has_models`/`build_initialize_config`
    /// прошли, а сам движок завершился инициализацию с ошибкой.
    fn write_junk_models(dir: &Path) {
        std::fs::create_dir_all(dir).expect("create the junk models directory");
        for name in ["det.rten", "rec.mnn", "dict.txt"] {
            std::fs::write(dir.join(name), b"junk-bytes").expect("write a junk model file");
        }
    }

    #[test]
    fn build_state_reports_missing_models_dir() {
        let cfg = Config {
            ocr_models_dir: PathBuf::from("definitely-missing-dir-12345"),
            ..Default::default()
        };
        let msg = build_state(&cfg)
            .err()
            .expect("build_state must fail without models")
            .to_string();
        assert!(msg.contains("OCR models not found in"), "unexpected: {msg}");
    }

    #[test]
    fn build_state_reports_engine_init_failure() {
        let dir =
            std::env::temp_dir().join(format!("dw-junk-models-{}", std::process::id()));
        write_junk_models(&dir);
        let cfg = Config {
            ocr_models_dir: dir,
            ..Default::default()
        };
        let msg = build_state(&cfg)
            .err()
            .expect("build_state must fail on junk models")
            .to_string();
        assert!(
            msg.contains("failed to initialize rusto engine"),
            "unexpected: {msg}"
        );
    }

    // ── main() startup error paths (run in a thread to observe the returned
    // error; the process env is shared, so we hold ENV_LOCK) ─────────────
    // ── пути ошибки при запуске main() (выполняем в потоке, чтобы видеть
    // возвращаемую ошибку; env процесса общий, держим ENV_LOCK) ─────────────

    #[inline(never)]
    #[test]
    fn main_reports_engine_init_failure() {
        let _env = ENV_LOCK.lock().unwrap();
        let junk = std::env::temp_dir().join(format!(
            "dw-junk-models-main-{}",
            std::process::id()
        ));
        write_junk_models(&junk);

        reset_docworks_env();
        unsafe {
            std::env::set_var("DOCWORKS_PORT", free_port().to_string());
            std::env::set_var("DOCWORKS_FILE_ROOT", "tests/fixtures");
            std::env::set_var("DOCWORKS_FONTS_DIR", "fonts");
            std::env::set_var("DOCWORKS_OCR_MODELS_DIR", junk.to_string_lossy().into_owned());
            std::env::set_var("DOCWORKS_OCR_POOL_SIZE", "1");
        }

        let result = std::thread::spawn(|| main()).join();
        let err = result
            .expect("main thread must not panic")
            .expect_err("main() must fail while building state")
            .to_string();
        assert!(
            err.contains("failed to initialize rusto engine"),
            "unexpected: {err}"
        );
    }

    #[inline(never)]
    #[test]
    fn main_reports_bind_failure() {
        let _env = ENV_LOCK.lock().unwrap();
        // Reserve exactly the (ip, port) that main() will bind to, so that
        // the server bind fails. Without DOCWORKS_API_KEY this is the
        // loopback address. Grabbing the wildcard instead is not enough on
        // Windows: binding to a specific IP is allowed to coexist with a
        // wildcard holder, so main() would listen forever and this test's
        // join() would hang.
        // Зарезервировать ровно тот (ip, порт), к которому привяжется main(),
        // чтобы привязка сервера завершилась ошибкой. Без DOCWORKS_API_KEY
        // это loopback-адрес. Захватить wildcard вместо него на Windows
        // недостаточно: привязка к конкретному IP разрешена сосуществовать
        // с держателем wildcard, и main() будет слушать вечно, а join()
        // этого теста повиснет.
        let port = free_port();
        let _held = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .expect("grab the test port");

        // reset_docworks_env() also clears DOCWORKS_API_KEY and
        // DOCWORKS_ALLOW_PUBLIC_BIND: both flip the bind to all interfaces,
        // where the reserved loopback holder no longer blocks it and main()
        // would listen forever (a machine-level DOCWORKS_API_KEY would
        // otherwise make this test hang).
        // reset_docworks_env() также сбрасывает DOCWORKS_API_KEY и
        // DOCWORKS_ALLOW_PUBLIC_BIND: оба переключают bind на все интерфейсы,
        // где зарезервированный loopback держатель уже не блокирует, и main()
        // слушает вечно (машинный DOCWORKS_API_KEY иначе повесил бы тест).
        reset_docworks_env();
        unsafe {
            std::env::set_var("DOCWORKS_PORT", port.to_string());
            std::env::set_var("DOCWORKS_FILE_ROOT", "tests/fixtures");
            std::env::set_var("DOCWORKS_FONTS_DIR", "fonts");
            std::env::set_var("DOCWORKS_OCR_MODELS_DIR", "models");
            std::env::set_var("DOCWORKS_OCR_POOL_SIZE", "0");
        }

        let result = std::thread::spawn(|| main()).join();
        let err = result
            .expect("main thread must not panic")
            .expect_err("main() must fail on the TCP bind")
            .to_string();
        assert!(!err.is_empty());
    }

    // ── tracing event closures: they must run with an active subscriber ──
    // ── замыкания событий tracing: должны выполняться с активным сабскрайбером ──

    #[test]
    fn tracing_event_closures_run_with_active_subscriber() {
        // Install the subscriber before generating events, so the field-capture
        // closures inside the tracing macros actually run.
        // Устанавливаем сабскрайбер до генерации событий, чтобы замыкания
        // захвата полей внутри макросов tracing реально выполнялись.
        std::sync::Once::new().call_once(|| {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
                .try_init();
        });

        // warn!("OCR returned empty text") — real engine, empty image → "".
        // warn!("OCR вернул пустой текст") — настоящий движок, пустое изображение → "".
        ensure_blank_png();
        let app = app_with_root(fixtures_root());
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"blank.png"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["text"], "");

        // error!("OCR failed") — poisoned pool → handler error branch.
        // — отравленный пул → ветка ошибки хендлера.
        let pool = OcrPool::new(Path::new("models"), 0).expect("initialize OCR pool");
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.poison_for_tests();
        }));
        let mut cfg = Config::default();
        cfg.file_root = fixtures_root();
        let pdfium = make_pdfium_in(vec![
            PathBuf::from("pdfium/bin/pdfium.dll"),
            PathBuf::from("pdfium.dll"),
        ]);
        let app = build_app(state_with(cfg, pool, pdfium));
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"blank.png"}"#);
        assert_eq!(status, Code::INTERNAL_SERVER_ERROR);
        assert!(String::from_utf8_lossy(&bytes).contains("OCR pool is poisoned"));

        // warn!("pdfium binding failed, trying the next candidate") —
        // the candidate exists as a file but is not a valid pdfium library.
        let _p = make_pdfium_in(vec![PathBuf::from("tests/fixtures/bad.pdf")]);
        // warn!("built-in pdfium not found; relying on the system library").
        let p = make_pdfium_in(Vec::new());
        let bytes = std::fs::read("tests/fixtures/sample_invoice.pdf").unwrap();
        let doc = pdf::load_document(&p, &bytes).unwrap();
        assert!(pdf::page_count(&doc) >= 1);
    }

    // ── ensure_file_root: the happy branch and the blocked (warn!) branch ──
    // ── ensure_file_root: успешная ветка и ветка блокировки (warn!) ─────────

    #[test]
    fn ensure_file_root_creates_directory_and_warns_when_blocked() {
        // Install a subscriber so the tracing::warn! event is fully evaluated
        // (a no-op if another test already installed one).
        // Устанавливаем сабскрайбер, чтобы событие tracing::warn! было
        // полностью оценено (ничего не делает, если его уже есть).
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
            .try_init();

        // A per-process sandbox: the test binary runs its tests in parallel.
        // The thread name (set by libtest) is sanitized: it may contain `::`.
        // Песочница на процесс: тесты бинарника выполняются параллельно.
        // Имя потока (задаёт libtest) санитизируем: в нём может быть `::`.
        let name = std::thread::current()
            .name()
            .unwrap_or("t")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect::<String>();
        let sandbox = std::env::temp_dir().join(format!(
            "dw-ensure-root-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&sandbox);
        std::fs::create_dir_all(&sandbox).expect("create the test sandbox");

        // Happy branch: the missing directory is created.
        // Успешная ветка: отсутствующий каталог создаётся.
        let happy = sandbox.join("DocWorksTemp");
        ensure_file_root(&happy);
        assert!(happy.is_dir(), "the happy branch must create the directory");

        // Blocked branch: an existing *file* stands where a directory is
        // needed → create_dir_all fails → the warn! branch runs, no panic.
        // Блокированная ветка: на месте нужного каталога стоит *файл* →
        // create_dir_all падает → срабатывает ветка warn! без паники.
        let blocker = sandbox.join("blocker-file");
        std::fs::write(&blocker, b"block").expect("write the blocker file");
        let blocked = blocker.join("DocWorksTemp");
        ensure_file_root(&blocked);

        let _ = std::fs::remove_dir_all(&sandbox);
    }

    // ── fixture-write error branch ─────────────────────────────────────────
    // ── ветка ошибки записи фикстуры ─────────────────────────────────────────

    #[test]
    fn ensure_blank_png_at_panics_when_parent_dir_is_missing() {
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ensure_blank_png_at(Path::new("tests/fixtures/definitely-missing-subdir/blank.png"));
        }));
        assert!(panicked.is_err(), "writing into a missing directory must panic");
    }

    // ── byte mode: endpoints accept base64 `data` alongside `file` ────
    // ── байтовый режим: эндпоинты принимают base64 `data` наряду с `file` ────

    /// `/pdf/to-image` with `data`: success, the %PDF check, both/neither set.
    ///
    /// `/pdf/to-image` с `data`: успех, проверка %PDF, оба/ни один.
    #[test]
    fn pdf_to_image_accepts_base64_data() {
        let app = app_pool_zero(fixtures_root());

        // invalid base64 → 400
        // некорректный base64 → 400
        let (status, bytes, _) = post_json(&app, "/pdf/to-image", r#"{"data":"!!"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid base64"));

        // valid base64, but not a PDF → 415
        // корректный base64, но не PDF → 415
        let (status, bytes, _) = post_json(&app, "/pdf/to-image", r#"{"data":"AQ=="}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(String::from_utf8_lossy(&bytes).contains("%PDF header expected"));

        // both inputs set → 400
        // заданы оба входа → 400
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-image",
            r#"{"file":"sample_invoice.pdf","data":"AQ=="}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("exactly one of"));

        // neither input set → 400
        // задан ни один вход → 400
        let (status, bytes, _) = post_json(&app, "/pdf/to-image", r#"{"format":"png"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("'data'"));

        // success: base64 PDF bytes → rendered jpg
        // успех: base64-байты PDF → отрендеренный jpg
        let (status, bytes, ct) = post_json(
            &app,
            "/pdf/to-image",
            &format!(r#"{{"data":"{}"}}"#, b64_fixture("sample_invoice.pdf")),
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "image/jpeg");
        assert!(bytes.len() > 1000);
    }

    /// `/pdf/to-images`: all pages at once, returned as a JSON array.
    ///
    /// `/pdf/to-images`: все страницы сразу, возвращаются JSON-массивом.

    /// Builds a `pages`-page PDF in memory (one empty image per page).
    ///
    /// Собирает PDF из `pages` страниц в памяти (по одному пустому изображению на страницу).
    fn multi_page_pdf(pages: usize) -> Vec<u8> {
        let img = ImageBuffer::from_pixel(40, 30, Rgba([10u8, 20, 30, 255]));
        let imgs = vec![img; pages];
        crate::to_pdf::images_to_pdf(&imgs, PageSize::A4, 10.0)
            .expect("building a PDF from a non-empty image list cannot fail")
    }

    /// Decodes a base64 field and returns the raw bytes.
    ///
    /// Декодирует base64-поле и возвращает сырые байты.
    fn from_b64(s: &str) -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.decode(s).expect("valid base64 in the test")
    }

    /// Byte mode + default jpg: a 3-page PDF is returned as a
    /// 3-element JSON array, each element a valid JPEG with the correct page number.
    ///
    /// Байтовый режим + jpg по умолчанию: 3-страничный PDF возвращается
    /// JSON-массивом из 3 элементов, каждый — валидный JPEG с правильным номером страницы.
    #[test]
    fn pdf_to_images_renders_every_page_to_base64_array() {
        let app = app_pool_zero(fixtures_root());
        let pdf_bytes = multi_page_pdf(3);
        assert!(pdf_bytes.starts_with(b"%PDF"));

        let (status, bytes, ct) = post_json(
            &app,
            "/pdf/to-images",
            &format!(r#"{{"data":"{}"}}"#, b64_bytes(&pdf_bytes)),
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "application/json");

        let arr: Vec<serde_json::Value> = serde_json::from_slice(&bytes).expect("body is a JSON array");
        assert_eq!(arr.len(), 3);
        for (i, item) in arr.iter().enumerate() {
            assert_eq!(item["page"], (i + 1) as u64);
            assert!(item["width"].as_u64().unwrap() > 100);
            assert!(item["height"].as_u64().unwrap() > 100);
            assert_eq!(item["mime"], "image/jpeg");
            let img = from_b64(item["data"].as_str().unwrap());
            assert!(img.starts_with(&[0xFF, 0xD8]), "JPEG magic bytes expected");
        }
    }

    /// File mode + all supported output formats (default jpg, png, bmp).
    ///
    /// Файловый режим + все поддерживаемые форматы вывода (jpg по умолчанию, png, bmp).
    #[test]
    fn pdf_to_images_file_mode_all_formats() {
        let app = app_pool_zero(fixtures_root());

        for (format, mime, magic) in [
            (None, "image/jpeg", &[0xFFu8, 0xD8][..]),
            (Some("png"), "image/png", &[0x89u8, 0x50, 0x4E, 0x47][..]),
            (Some("bmp"), "image/bmp", &[0x42u8, 0x4D][..]),
        ] {
            let body = match format {
                Some(f) => format!(r#"{{"file":"sample_invoice.pdf","format":"{f}"}}"#),
                None => r#"{"file":"sample_invoice.pdf"}"#.to_string(),
            };
            let (status, bytes, ct) = post_json(&app, "/pdf/to-images", &body);
            assert_eq!(status, Code::OK, "format {format:?} failed");
            assert_eq!(ct, "application/json");

            let arr: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(arr.len(), 1);
            assert_eq!(arr[0]["mime"], mime);
            let img = from_b64(arr[0]["data"].as_str().unwrap());
            assert!(img.starts_with(&magic), "magic for format {format:?}");
        }
    }

    /// `width` exercises the per-page size-recompute branch.
    ///
    /// `width` включает ветку пересчёта размера постранично.
    #[test]
    fn pdf_to_images_resizes_pages_when_requested() {
        let app = app_pool_zero(fixtures_root());

        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-images",
            &format!(r#"{{"data":"{}","width":50}}"#, b64_fixture("sample_invoice.pdf")),
        );
        assert_eq!(status, Code::OK);

        let arr: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["width"], 50);
        // Aspect ratio preserved: height computed from the width.
        // Сохранено соотношение сторон: высота вычислена из ширины.
        assert!(arr[0]["height"].as_u64().unwrap() >= 50);
    }

    /// `keep_ratio`: both sides given → fit into the box (default) or exact size.
    ///
    /// `keep_ratio`: заданы обе стороны → вписывание в рамку (по умолчанию) или точный размер.
    #[test]
    fn pdf_to_images_keep_ratio_modes() {
        let app = app_pool_zero(fixtures_root());

        // Reference render without resize, to learn the page's pixel size.
        // Референсный рендер без ресайза, чтобы узнать пиксельный размер страницы.
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-images",
            &format!(r#"{{"data":"{}"}}"#, b64_fixture("sample_invoice.pdf")),
        );
        assert_eq!(status, Code::OK);
        let base: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap();
        let (ow, oh) = (base[0]["width"].as_u64().unwrap() as f64,
                        base[0]["height"].as_u64().unwrap() as f64);
        assert!(ow > 50.0 && oh > 50.0, "page must be larger than the test box");

        // keep_ratio=true (default): page fitted into 50x50, aspect ratio preserved
        // keep_ratio=true (по умолчанию): страница вписана в 50x50, соотношение сторон сохранено
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-images",
            &format!(r#"{{"data":"{}","width":50,"height":50,"keep_ratio":true}}"#, b64_fixture("sample_invoice.pdf")),
        );
        assert_eq!(status, Code::OK);
        let arr: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap();
        let (tw, th) = (arr[0]["width"].as_u64().unwrap() as f64,
                        arr[0]["height"].as_u64().unwrap() as f64);
        assert!(tw <= 50.0 && th <= 50.0, "must fit within the 50x50 box, got {}x{}", tw, th);
        assert!(
            (tw / ow - th / oh).abs() < 0.01,
            "aspect ratio must be preserved: {}x{} vs original {}x{}",
            tw, th, ow, oh
        );

        // default (flag omitted) — keep_ratio=true
        // по умолчанию (флаг опущен) — keep_ratio=true
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-images",
            &format!(r#"{{"data":"{}","width":50,"height":50}}"#, b64_fixture("sample_invoice.pdf")),
        );
        assert_eq!(status, Code::OK);
        let arr: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap();
        assert!(arr[0]["width"].as_u64().unwrap() <= 50 && arr[0]["height"].as_u64().unwrap() <= 50);

        // keep_ratio=false → exact 50x50
        // keep_ratio=false → точные 50x50
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-images",
            &format!(r#"{{"data":"{}","width":50,"height":50,"keep_ratio":false}}"#, b64_fixture("sample_invoice.pdf")),
        );
        assert_eq!(status, Code::OK);
        let arr: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(arr[0]["width"], 50);
        assert_eq!(arr[0]["height"], 50);
    }

    /// Error paths: broken body, broken input, corrupted and empty documents.
    ///
    /// Пути ошибки: битое тело, битый ввод, повреждённые и пустые документы.
    #[test]
    fn pdf_to_images_rejects_bad_input() {
        let app = app_pool_zero(fixtures_root());

        // 422: wrong field type
        // 422: неверный тип поля
        let (status, _, _) = post_json(&app, "/pdf/to-images", r#"{"file":123}"#);
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);

        // 400: unknown output format (checked before input resolution)
        // 400: неизвестный формат вывода (проверяется до разрешения входа)
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-images",
            r#"{"file":"sample_invoice.pdf","format":"gif"}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("unknown image format"));

        // 404: file missing (file mode)
        // 404: файла нет (file-режим)
        let (status, _, _) = post_json(&app, "/pdf/to-images", r#"{"file":"nope.pdf"}"#);
        assert_eq!(status, Code::NOT_FOUND);

        // 415: file is not a PDF (wrong extension)
        // 415: файл не PDF (неверное расширение)
        let (status, _, _) = post_json(&app, "/pdf/to-images", r#"{"file":"sample_invoice.png"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);

        // 400: invalid base64
        let (status, bytes, _) = post_json(&app, "/pdf/to-images", r#"{"data":"!!"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid base64"));

        // 415: valid base64, but not a PDF
        let (status, bytes, _) = post_json(&app, "/pdf/to-images", r#"{"data":"AQ=="}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(String::from_utf8_lossy(&bytes).contains("%PDF header expected"));

        // 400: both inputs set
        // 400: заданы оба входа
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-images",
            r#"{"file":"sample_invoice.pdf","data":"AQ=="}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("exactly one of"));

        // 400: neither input set
        // 400: задан ни один вход
        let (status, _, _) = post_json(&app, "/pdf/to-images", r#"{"format":"png"}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // 400: corrupt PDF
        let (status, _, _) = post_json(&app, "/pdf/to-images", r#"{"file":"bad.pdf"}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // 400: page-less PDF
        // 400: PDF без страниц
        let (status, bytes, _) = post_json(&app, "/pdf/to-images", r#"{"file":"empty_pages.pdf"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("the document has no pages"));
    }

    /// `/image/resize` with `data`: covers the Png/Jpeg/Bmp sniffer branches and
    /// the unknown format, plus the conversion and guard branches.
    ///
    /// `/image/resize` с `data`: покрывает ветки sniffer'а Png/Jpeg/Bmp и
    /// неизвестный формат, плюс ветки конвертации и guards.
    #[test]
    fn image_resize_accepts_base64_data_in_all_formats() {
        let app = app_pool_zero(fixtures_root());

        // one pass per supported input format (output format = input format)
        // один проход на каждый поддерживаемый входной формат (формат вывода = входной)
        for (kind, ct) in [
            (FileKind::Png, "image/png"),
            (FileKind::Jpg, "image/jpeg"),
            (FileKind::Bmp, "image/bmp"),
        ] {
            let (status, bytes, resp_ct) = post_json(
                &app,
                "/image/resize",
                &format!(r#"{{"data":"{}","width":16}}"#, small_image(kind)),
            );
            assert_eq!(status, Code::OK, "base64 resize {:?} failed", kind);
            assert_eq!(resp_ct, ct);
            assert!(!bytes.is_empty());
        }

        // conversion on the way (Jpeg in, Png out)
        // конвертация по пути (Jpeg на входе, Png на выходе)
        let (status, _, ct) = post_json(
            &app,
            "/image/resize",
            &format!(r#"{{"data":"{}","width":16,"format":"png"}}"#, small_image(FileKind::Jpg)),
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "image/png");

        // unknown sniffer branch → 415
        // неизвестная ветка sniffer'а → 415
        let (status, bytes, _) = post_json(&app, "/image/resize", r#"{"data":"AQ==","width":16}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(String::from_utf8_lossy(&bytes).contains(".jpg, .png or .bmp image"));

        // invalid base64 → 400
        // некорректный base64 → 400
        let (status, _, _) = post_json(&app, "/image/resize", r#"{"data":"!!","width":16}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // both inputs set → 400
        // заданы оба входа → 400
        let (status, _, _) = post_json(
            &app,
            "/image/resize",
            r#"{"file":"blank.png","data":"AQ==","width":16}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);

        // neither input set → 400
        // задан ни один вход → 400
        let (status, _, _) = post_json(&app, "/image/resize", r#"{"width":16}"#);
        assert_eq!(status, Code::BAD_REQUEST);
    }

    /// `/images/to-pdf` with `data` (a base64 list) and both empty-list branches.
    ///
    /// `/images/to-pdf` с `data` (base64-списком) и обеими пустыми ветками списка.
    #[test]
    fn images_to_pdf_accepts_base64_data_list() {
        let app = app_pool_zero(fixtures_root());
        let png_b64 = small_image(FileKind::Png);
        let jpg_b64 = small_image(FileKind::Jpg);

        // one base64 image → one page
        // одно base64-изображение → одна страница
        let (status, bytes, ct) = post_json(
            &app,
            "/images/to-pdf",
            &format!(r#"{{"data":["{}"]}}"#, png_b64),
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "application/pdf");
        assert!(bytes.starts_with(b"%PDF"));

        // two pages, mixed formats
        // две страницы, смешанные форматы
        let (status, bytes, _) = post_json(
            &app,
            "/images/to-pdf",
            &format!(r#"{{"data":["{}","{}"]}}"#, png_b64, jpg_b64),
        );
        assert_eq!(status, Code::OK);
        assert!(bytes.starts_with(b"%PDF"));

        // empty data list → 400
        // пустой список data → 400
        let (status, bytes, _) = post_json(&app, "/images/to-pdf", r#"{"data":[]}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("at least one base64 image"));

        // empty file list (just a comma) → 400
        // пустой список файлов (только запятая) → 400
        let (status, bytes, _) = post_json(&app, "/images/to-pdf", r#"{"files":","}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("at least one path"));

        // invalid base64 in the list → 400
        // некорректный base64 в списке → 400
        let (status, bytes, _) = post_json(&app, "/images/to-pdf", r#"{"data":["!!"]}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid base64"));

        // unrecognized image in the list → 415
        // нераспознанное изображение в списке → 415
        let (status, _, _) = post_json(&app, "/images/to-pdf", r#"{"data":["AQ=="]}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);

        // corrupt image bytes → format recognized, decoding fails → 400
        // (a truncated real PNG: enough for the signature, too short to decode)
        // битые байты изображения → формат распознан, декодирование падает → 400
        // (обрезанный настоящий PNG: достаточно для сигнатуры, слишком коротко для декодирования)
        let png_bytes = std::fs::read(fixtures_root().join("blank.png")).unwrap();
        let corrupt_b64 = b64_bytes(&png_bytes[..20]);
        let (status, bytes, _) = post_json(
            &app,
            "/images/to-pdf",
            &format!(r#"{{"data":["{}"]}}"#, corrupt_b64),
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to decode image"));

        // both inputs set → 400
        // заданы оба входа → 400
        let (status, bytes, _) = post_json(
            &app,
            "/images/to-pdf",
            r#"{"files":"blank.png","data":["AQ=="]}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("exactly one of"));

        // neither input set → 400
        // задан ни один вход → 400
        let (status, bytes, _) = post_json(&app, "/images/to-pdf", r#"{}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("'files'"));
    }

    /// `/ocr` with `data`: PDF bytes, image bytes and the guard branches.
    ///
    /// `/ocr` с `data`: байты PDF, байты изображения и ветки guards.
    #[test]
    fn ocr_accepts_base64_data() {
        // The guard branches (they fail before the engine is needed).
        // Ветки guards (падают до необходимости движка).
        let app = app_pool_zero(fixtures_root());

        // unrecognized bytes → 415
        // нераспознанные байты → 415
        let (status, _, _) = post_json(&app, "/ocr", r#"{"data":"AQ=="}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);

        // invalid base64 → 400
        // некорректный base64 → 400
        let (status, _, _) = post_json(&app, "/ocr", r#"{"data":"!!"}"#);
        assert_eq!(status, Code::BAD_REQUEST);

        // both inputs set → 400
        // заданы оба входа → 400
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"file":"blank.png","data":"AQ=="}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("exactly one of"));

        // neither input set → 400
        // задан ни один вход → 400
        let (status, bytes, _) = post_json(&app, "/ocr", r#"{"pages":"1"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("'file'"));

        // Success branches (a real OCR pool is required).
        // Ветки успеха (нужен реальный пул OCR).
        let app = app_with_root(fixtures_root());

        // base64 PDF bytes → recognized (the text for this fixture may be empty)
        // base64-байты PDF → распознано (текст для этой фикстуры может быть пустым)
        let (status, bytes, _) = post_json(
            &app,
            "/ocr",
            &format!(r#"{{"data":"{}"}}"#, b64_fixture("sample_invoice.pdf")),
        );
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 1);
        assert!(v["text"].is_string());

        // base64 image bytes → 200, one page (blank.png — a proven-safe OCR input)
        // base64-байты изображения → 200, одна страница (blank.png — проверенно безопасный ввод OCR)
        let (status, bytes, _) = post_json(
            &app,
            "/ocr",
            &format!(r#"{{"data":"{}"}}"#, b64_fixture("blank.png")),
        );
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 1);
    }

    /// `/pdf/info`: page count, version, geometry, paper size, metadata.
    ///
    /// `/pdf/info`: число страниц, версия, геометрия, размер бумаги, метаданные.
    #[test]
    fn pdf_info_reports_document_properties() {
        let app = app_pool_zero(fixtures_root());

        // info_rich.pdf: A4 portrait, v1.7, 8 metadata keys
        // info_rich.pdf: A4 книжный, v1.7, 8 ключей метаданных
        let (status, bytes, ct) = post_json(&app, "/pdf/info", r#"{"file":"info_rich.pdf"}"#);
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "application/json");
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pages"], 1);
        assert_eq!(v["pdf_version"], "1.7");
        assert_eq!(v["width"], 595.0);
        assert_eq!(v["height"], 842.0);
        assert_eq!(v["orientation"], "portrait");
        assert_eq!(v["paper_size"], "A4");
        let meta = v["metadata"].as_object().unwrap();
        assert_eq!(meta.len(), 8);
        assert_eq!(meta["Title"], "DocWorks Info Fixture");
        let expected_size = std::fs::metadata(fixtures_root().join("info_rich.pdf"))
            .unwrap()
            .len();
        assert_eq!(v["file_size"], expected_size);

        // landscape.pdf: A4 landscape, no metadata
        // landscape.pdf: A4 альбомный, метаданные отсутствуют
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{"file":"landscape.pdf"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["orientation"], "landscape");
        assert_eq!(v["paper_size"], "A4 landscape");
        assert!(v["metadata"].as_object().unwrap().is_empty());

        // custom_size.pdf: non-standard → custom millimeters
        // custom_size.pdf: нестандартный → кастомные миллиметры
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{"file":"custom_size.pdf"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["paper_size"], "custom 35\u{00d7}71 mm");

        // sample_invoice.pdf: v1.3, exactly one metadata key
        // sample_invoice.pdf: v1.3, ровно один ключ метаданных
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{"file":"sample_invoice.pdf"}"#);
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pdf_version"], "1.3");
        assert_eq!(v["metadata"].as_object().unwrap().len(), 1);

        // byte mode: base64 bytes of the same PDF fixture
        // байтовый режим: base64-байты PDF той же фикстуры
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/info",
            &format!(r#"{{"data":"{}"}}"#, b64_fixture("sample_invoice.pdf")),
        );
        assert_eq!(status, Code::OK);
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["pdf_version"], "1.3");
        assert_eq!(v["pages"], 1);
    }

    /// `/pdf/info`: input guards (bad PDF, zero pages, data kind, 422).
    #[test]
    fn pdf_info_rejects_bad_input() {
        let app = app_pool_zero(fixtures_root());

        // undecodable PDF → 400
        // недекодируемый PDF → 400
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{"file":"bad.pdf"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to open PDF"));

        // PDF with zero pages → 400
        // PDF с нулём страниц → 400
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{"file":"empty_pages.pdf"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("the PDF has no pages to describe"));

        // data that is not a PDF → 415
        // data, не являющаяся PDF → 415
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/info",
            &format!(r#"{{"data":"{}"}}"#, small_image(FileKind::Png)),
        );
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(String::from_utf8_lossy(&bytes).contains("%PDF header expected"));

        // both inputs set → 400
        // заданы оба входа → 400
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/info",
            r#"{"file":"info_rich.pdf","data":"AQ=="}"#,
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("exactly one of"));

        // neither input set → 400
        // задан ни один вход → 400
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("'data'"));

        // file missing on disk → 404
        // отсутствующий файл на диске → 404
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{"file":"no_such_file.pdf"}"#);
        assert_eq!(status, Code::NOT_FOUND);
        assert!(String::from_utf8_lossy(&bytes).contains("not found"));

        // wrong (but supported) extension → 415 (type check in read_file)
        // неверное (но поддерживаемое) расширение → 415 (проверка типа в read_file)
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{"file":"sample_invoice.png"}"#);
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(String::from_utf8_lossy(&bytes).contains("extension mismatch"));

        // body of the wrong type → 422
        // тело неверного типа → 422
        let (status, bytes, _) = post_json(&app, "/pdf/info", r#"{"file":123}"#);
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
    }

    // ── Temp-file mode (output=file) and temp-file management endpoints ─────

    /// A unique empty `DOCWORKS_FILE_ROOT` per test, so that parallel tests do
    /// not interfere with each other.
    ///
    /// Уникальный пустой `DOCWORKS_FILE_ROOT` на каждый тест, чтобы параллельные
    /// тесты не пересекались.
    fn isolated_root(tag: &str) -> PathBuf {
        let r = std::env::temp_dir().join(format!("dw-main-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&r);
        std::fs::create_dir_all(&r).unwrap();
        r
    }

    /// All seven byte endpoints honor `output='file'` (+`temp_id`):
    /// the response carries a `<id>.<ext>` / `<temp_id>/<id>.<ext>` name
    /// and the file exists on disk with the correct content.
    ///
    /// Все семь байтовых эндпоинтов уважают `output='file'` (+`temp_id`):
    /// ответ несёт имя `<id>.<ext>` / `<temp_id>/<id>.<ext>`, а файл
    /// существует на диске с верным содержимым.
    #[test]
    fn temp_file_mode_on_all_byte_endpoints() {
        let root = isolated_root("file-mode");
        let app = app_pool_zero(root.clone());
        let pdf_b64 = b64_fixture("sample_invoice.pdf");
        let png_b64 = small_image(FileKind::Png);
        let docx_b64 = b64_fixture("sample.docx");

        // /pdf/to-image → <tid>/<id>.jpg
        let (status, bytes, ct) = post_json(
            &app,
            "/pdf/to-image",
            &format!(r#"{{"data":"{pdf_b64}","output":"file","temp_id":"grp-1"}}"#),
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "application/json");
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(name.starts_with("grp-1/"), "name was: {name}");
        assert!(name.ends_with(".jpg"), "name was: {name}");
        let on_disk = std::fs::read(root.join(&name)).unwrap();
        assert!(on_disk.starts_with(&[0xFF, 0xD8]), "expected JPEG bytes");

        // /pdf/to-images → array with `name` (no `data`) per page
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-images",
            &format!(r#"{{"data":"{pdf_b64}","output":"file","temp_id":"grp-1"}}"#),
        );
        assert_eq!(status, Code::OK);
        let arr: Vec<serde_json::Value> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(arr.len(), 1);
        assert!(arr[0].get("data").is_none(), "file mode must not embed data");
        let name = arr[0]["name"].as_str().unwrap().to_string();
        assert!(name.starts_with("grp-1/"), "name was: {name}");
        assert!(std::fs::read(root.join(&name)).unwrap().starts_with(&[0xFF, 0xD8]));

        // /image/resize → <tid>/<id>.png (input format kept)
        let (status, bytes, _) = post_json(
            &app,
            "/image/resize",
            &format!(r#"{{"data":"{png_b64}","width":16,"output":"file","temp_id":"grp-1"}}"#),
        );
        assert_eq!(status, Code::OK);
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(name.starts_with("grp-1/") && name.ends_with(".png"), "name was: {name}");
        assert!(std::fs::read(root.join(&name)).unwrap().starts_with(&[0x89, 0x50, 0x4E, 0x47]));

        // /images/to-pdf → <tid>/<id>.pdf
        let (status, bytes, _) = post_json(
            &app,
            "/images/to-pdf",
            &format!(r#"{{"data":["{png_b64}"],"output":"file","temp_id":"grp-1"}}"#),
        );
        assert_eq!(status, Code::OK);
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(name.starts_with("grp-1/") && name.ends_with(".pdf"), "name was: {name}");
        assert!(std::fs::read(root.join(&name)).unwrap().starts_with(b"%PDF"));

        // /markdown/to-pdf → <tid>/<id>.pdf
        let (status, bytes, _) = post_json(
            &app,
            "/markdown/to-pdf",
            r#"{"text":"hello","output":"file","temp_id":"grp-1"}"#,
        );
        assert_eq!(status, Code::OK);
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(name.starts_with("grp-1/") && name.ends_with(".pdf"), "name was: {name}");
        assert!(std::fs::read(root.join(&name)).unwrap().starts_with(b"%PDF"));

        // /docx/to-text → <tid>/<id>.txt
        let (status, bytes, _) = post_json(
            &app,
            "/docx/to-text",
            &format!(r#"{{"data":"{docx_b64}","output":"file","temp_id":"grp-1"}}"#),
        );
        assert_eq!(status, Code::OK);
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(name.starts_with("grp-1/") && name.ends_with(".txt"), "name was: {name}");
        let body = String::from_utf8_lossy(&std::fs::read(root.join(&name)).unwrap()).into_owned();
        assert!(body.contains("Годовой отчёт"), "body was: {body}");

        // /docx/to-markdown → <tid>/<id>.md
        let (status, bytes, _) = post_json(
            &app,
            "/docx/to-markdown",
            &format!(r#"{{"data":"{docx_b64}","output":"file","temp_id":"grp-1"}}"#),
        );
        assert_eq!(status, Code::OK);
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(name.starts_with("grp-1/") && name.ends_with(".md"), "name was: {name}");
        let body = String::from_utf8_lossy(&std::fs::read(root.join(&name)).unwrap()).into_owned();
        assert!(body.starts_with("# Годовой отчёт"), "body was: {body}");

        // Anonymous mode (no temp_id) → <id>.jpg right under the root
        // Анонимный режим (без temp_id) → <id>.jpg прямо под корнем
        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-image",
            &format!(r#"{{"data":"{pdf_b64}","output":"file"}}"#),
        );
        assert_eq!(status, Code::OK);
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(name.ends_with(".jpg"), "name was: {name}");
        assert_eq!(name.matches('/').count(), 0, "expected <id>.jpg directly under the root: {name}");

        // The whole group is removed via /temp/clean
        // Вся группа уходит через /temp/clean
        let (status, bytes, _) = post_json(&app, "/temp/clean", r#"{"temp_id":"grp-1"}"#);
        assert_eq!(status, Code::OK);
        assert!(
            serde_json::from_slice::<serde_json::Value>(&bytes)
                .unwrap()["temp_id"]
                .as_str()
                == Some("grp-1")
        );
        assert!(!root.join("grp-1").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    /// `output` must be `data` or `file`, and `temp_id` is only meaningful
    /// with `output='file'` — checked on every byte endpoint.
    ///
    /// `output` должен быть `data` или `file`, а `temp_id` имеет смысл
    /// только с `output='file'` — проверяется на каждом байтовом эндпоинте.
    #[test]
    fn temp_output_validation_per_endpoint() {
        let app = app_pool_zero(fixtures_root());
        let pdf_b64 = b64_fixture("sample_invoice.pdf");
        let png_b64 = small_image(FileKind::Png);
        let docx_b64 = b64_fixture("sample.docx");

        let endpoints: Vec<(&str, String)> = vec![
            (
                "/pdf/to-image",
                format!(r#"{{"data":"{pdf_b64}","output":"blob","temp_id":"g1"}}"#),
            ),
            (
                "/pdf/to-images",
                format!(r#"{{"data":"{pdf_b64}","output":"blob","temp_id":"g1"}}"#),
            ),
            (
                "/image/resize",
                format!(r#"{{"data":"{png_b64}","width":16,"output":"blob","temp_id":"g1"}}"#),
            ),
            (
                "/images/to-pdf",
                format!(r#"{{"data":["{png_b64}"],"output":"blob","temp_id":"g1"}}"#),
            ),
            (
                "/markdown/to-pdf",
                r#"{"text":"x","output":"blob","temp_id":"g1"}"#.to_string(),
            ),
            (
                "/docx/to-text",
                format!(r#"{{"data":"{docx_b64}","output":"blob","temp_id":"g1"}}"#),
            ),
            (
                "/docx/to-markdown",
                format!(r#"{{"data":"{docx_b64}","output":"blob","temp_id":"g1"}}"#),
            ),
        ];

        for (path, body) in &endpoints {
            // unknown `output` value → 400
            // неизвестное значение `output` → 400
            let (status, bytes, _) = post_json(&app, path, body);
            assert_eq!(status, Code::BAD_REQUEST, "{path}: bad output value");
            assert!(
                String::from_utf8_lossy(&bytes).contains("unknown 'output' value"),
                "{path}: message"
            );
        }

        // `temp_id` with the default output (data) → 400 on each endpoint
        // `temp_id` со значением по умолчанию (data) → 400 на каждом эндпоинте
        let bodies: Vec<(&str, String)> = vec![
            (
                "/pdf/to-image",
                format!(r#"{{"data":"{pdf_b64}","temp_id":"g1"}}"#),
            ),
            (
                "/pdf/to-images",
                format!(r#"{{"data":"{pdf_b64}","temp_id":"g1"}}"#),
            ),
            (
                "/image/resize",
                format!(r#"{{"data":"{png_b64}","width":16,"temp_id":"g1"}}"#),
            ),
            (
                "/images/to-pdf",
                format!(r#"{{"data":["{png_b64}"],"temp_id":"g1"}}"#),
            ),
            (
                "/markdown/to-pdf",
                r#"{"text":"x","temp_id":"g1"}"#.to_string(),
            ),
            (
                "/docx/to-text",
                format!(r#"{{"data":"{docx_b64}","temp_id":"g1"}}"#),
            ),
            (
                "/docx/to-markdown",
                format!(r#"{{"data":"{docx_b64}","temp_id":"g1"}}"#),
            ),
        ];
        for (path, body) in &bodies {
            let (status, bytes, _) = post_json(&app, path, body);
            assert_eq!(status, Code::BAD_REQUEST, "{path}: temp_id in byte mode");
            assert!(
                String::from_utf8_lossy(&bytes).contains("'temp_id' is only allowed with output='file'"),
                "{path}: message"
            );
        }
    }

    /// `POST /temp/upload`: stores base64 data, detects the type, honors
    /// `temp_id`, and checks the round trip via `/temp/download` + `/temp/delete`.
    ///
    /// `POST /temp/upload`: сохраняет base64-data, определяет тип, уважает
    /// `temp_id` и проверяет передачу туда-обратно через `/temp/download` + `/temp/delete`.
    #[test]
    fn temp_upload_stores_sniffs_and_round_trips() {
        let root = isolated_root("temp-add");
        let app = app_pool_zero(root.clone());

        // PDF detection by signature
        // Определение PDF по сигнатуре
        let pdf_b64 = b64_fixture("sample_invoice.pdf");
        let (status, bytes, ct) = post_json(
            &app,
            "/temp/upload",
            &format!(r#"{{"data":"{pdf_b64}"}}"#),
        );
        assert_eq!(status, Code::OK);
        assert_eq!(ct, "application/json");
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!name.contains('/') && name.ends_with(".pdf"), "name was: {name}");
        let stored = std::fs::read(root.join(&name)).unwrap();
        let pdf_bytes = std::fs::read(fixtures_root().join("sample_invoice.pdf")).unwrap();
        assert_eq!(stored, pdf_bytes, "stored bytes must match the input");

        // read it back via /temp/download (raw bytes, octet-stream)
        // читаем обратно через /temp/download (сырые байты, octet-stream)
        let (status, fbytes, fct) = post_json(&app, "/temp/download", &format!(r#"{{"name":"{name}"}}"#));
        assert_eq!(status, Code::OK);
        assert_eq!(fct, "application/octet-stream");
        assert_eq!(fbytes, pdf_bytes);

        // image detection + temp_id grouping
        // Определение изображения + группировка temp_id
        let png_b64 = small_image(FileKind::Png);
        let (status, bytes, _) = post_json(
            &app,
            "/temp/upload",
            &format!(r#"{{"data":"{png_b64}","temp_id":"grp-9"}}"#),
        );
        assert_eq!(status, Code::OK);
        let name2 = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(name2.starts_with("grp-9/") && name2.ends_with(".png"), "name was: {name2}");

        // delete-by-name removes exactly this file
        // delete-by-name удаляет ровно этот файл
        let (status, bytes, _) = post_json(&app, "/temp/delete", &format!(r#"{{"name":"{name}"}}"#));
        assert_eq!(status, Code::OK);
        assert!(
            serde_json::from_slice::<serde_json::Value>(&bytes)
                .unwrap()["name"]
                .as_str()
                == Some(name.as_str())
        );
        assert!(!root.join(&name).exists());
        // the grouped file is untouched
        // сгруппированный файл не тронут
        assert!(root.join(&name2).exists());

        // 415: unrecognized bytes
        // 415: нераспознанные байты
        let (status, bytes, _) = post_json(
            &app,
            "/temp/upload",
            &format!(r#"{{"data":"{}"}}"#, b64_bytes(b"plain text, not a document")),
        );
        assert_eq!(status, Code::UNSUPPORTED_MEDIA_TYPE);
        assert!(String::from_utf8_lossy(&bytes).contains("unknown file type"));

        // 400: invalid base64
        // 400: некорректный base64
        let (status, bytes, _) = post_json(&app, "/temp/upload", r#"{"data":"!!"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid base64"));

        // 400: empty temp_id / forbidden characters
        // 400: пустой temp_id / запрещённые символы
        let (status, bytes, _) = post_json(
            &app,
            "/temp/upload",
            &format!(r#"{{"data":"{png_b64}","temp_id":""}}"#),
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("'temp_id' must not be empty"));
        let (status, bytes, _) = post_json(
            &app,
            "/temp/upload",
            &format!(r#"{{"data":"{png_b64}","temp_id":"a b"}}"#),
        );
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("[A-Za-z0-9_-]"));

        // 422: wrong type for `data`
        // 422: неверный тип для `data`
        let (status, bytes, _) = post_json(&app, "/temp/upload", r#"{"data":123}"#);
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));

        // 422: missing required `data`
        let (status, bytes, _) = post_json(&app, "/temp/upload", r#"{}"#);
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("missing field"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// Error rules for `POST /temp/delete` and `POST /temp/clean`.
    ///
    /// Правила ошибок `POST /temp/delete` и `POST /temp/clean`.
    #[test]
    fn temp_delete_rules() {
        let root = isolated_root("temp-del");
        let app = app_pool_zero(root.clone());

        // 404: no such file / group
        // 404: нет такого файла / группы
        let (status, bytes, _) = post_json(&app, "/temp/delete", r#"{"name":"temp/nope.png"}"#);
        assert_eq!(status, Code::NOT_FOUND);
        assert!(String::from_utf8_lossy(&bytes).contains("not found"));
        let (status, bytes, _) = post_json(&app, "/temp/clean", r#"{"temp_id":"ghost"}"#);
        assert_eq!(status, Code::NOT_FOUND);
        assert!(String::from_utf8_lossy(&bytes).contains("not found"));

        // 400: invalid name formats (traversal, empty segments, drive letter)
        // 400: некорректные форматы имён (traversal, пустые сегменты, буква диска)
        for bad in ["../x.png", "a//b.png", "/abs.png", "C:x.png", "temp/a/../b.png", "temp//x.png", " "] {
            let (status, bytes, _) = post_json(
                &app,
                "/temp/delete",
                &format!(r#"{{"name":"{bad}"}}"#),
            );
            assert_eq!(status, Code::BAD_REQUEST, "name: {bad:?}");
            assert!(
                String::from_utf8_lossy(&bytes).contains("temp-file name"),
                "name {bad:?}: message"
            );
        }

        // 400: bad temp_id charset for /temp/clean
        let (status, bytes, _) = post_json(&app, "/temp/clean", r#"{"temp_id":"a b"}"#);
        assert_eq!(status, Code::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&bytes).contains("[A-Za-z0-9_-]"));

        // 422: wrong field types
        // 422: неверные типы полей
        let (status, bytes, _) = post_json(&app, "/temp/delete", r#"{"name":123}"#);
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
        let (status, bytes, _) = post_json(&app, "/temp/clean", r#"{"temp_id":123}"#);
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// Success and error rules for `POST /temp/download`.
    ///
    /// Правила успеха и ошибок `POST /temp/download`.
    #[test]
    fn temp_download_rules() {
        let root = isolated_root("file-get");
        let app = app_pool_zero(root.clone());

        // 404: no such file
        // 404: нет такого файла
        let (status, bytes, _) = post_json(&app, "/temp/download", r#"{"name":"temp/nope.png"}"#);
        assert_eq!(status, Code::NOT_FOUND);
        assert!(String::from_utf8_lossy(&bytes).contains("not found"));

        // 400: invalid name formats (empty segments, traversal, drive letter)
        // 400: некорректные форматы имён (пустые сегменты, traversal, буква диска)
        for bad in ["a//b.png", "..", "C:x.png"] {
            let (status, bytes, _) = post_json(&app, "/temp/download", &format!(r#"{{"name":"{bad}"}}"#));
            assert_eq!(status, Code::BAD_REQUEST, "name: {bad:?}");
            assert!(
                String::from_utf8_lossy(&bytes).contains("temp-file name"),
                "name {bad:?}: message"
            );
        }

        // success: exact bytes back, octet-stream content type
        // успех: точные байты обратно, content-type octet-stream
        let png_b64 = small_image(FileKind::Png);
        let (status, bytes, _) = post_json(
            &app,
            "/temp/upload",
            &format!(r#"{{"data":"{png_b64}"}}"#),
        );
        assert_eq!(status, Code::OK);
        let name = serde_json::from_slice::<serde_json::Value>(&bytes)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        let (status, fbytes, fct) = post_json(&app, "/temp/download", &format!(r#"{{"name":"{name}"}}"#));
        assert_eq!(status, Code::OK);
        assert_eq!(fct, "application/octet-stream");
        assert_eq!(fbytes, crate::image::encode(
            &::image::ImageBuffer::from_pixel(8, 8, Rgba([255u8, 0, 0, 255])),
            FileKind::Png,
            None
        ).unwrap());

        // 422: wrong type for `name`
        // 422: неверный тип для `name`
        let (status, bytes, _) = post_json(&app, "/temp/download", r#"{"name":123}"#);
        assert_eq!(status, Code::UNPROCESSABLE_ENTITY);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid type"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// File mode returns 500 when the target directory cannot be created
    /// (the group dir or the root itself exists as a *file*) — both the
    /// shared helper and the per-page loop of `/pdf/to-images` must
    /// propagate this error.
    ///
    /// Файловый режим возвращает 500, когда целевой каталог нельзя создать
    /// (каталог группы или сам корень существует как *файл*) — и общий хелпер,
    /// и постраничный цикл `/pdf/to-images` должны передать эту ошибку.
    #[test]
    fn temp_file_mode_fails_cleanly_when_blocked() {
        let root = isolated_root("blocked");
        // `g1` is a *file* → create_dir_all of the group dir must fail.
        // `g1` — *файл* → create_dir_all каталога группы должен упасть.
        std::fs::write(root.join("g1"), b"blocker").unwrap();
        let app = app_pool_zero(root.clone());
        let pdf_b64 = b64_fixture("sample_invoice.pdf");

        let (status, bytes, _) = post_json(
            &app,
            "/pdf/to-image",
            &format!(r#"{{"data":"{pdf_b64}","output":"file","temp_id":"g1"}}"#),
        );
        assert_eq!(status, Code::INTERNAL_SERVER_ERROR);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to create directory"));

        // Anonymous mode writes directly into the root: a second app whose
        // root is a *file* must fail the same way.
        // Анонимный режим пишет прямо в корень: второе приложение, у которого
        // корень — *файл*, должно упасть тем же.
        let anon_root = root.join("anon");
        std::fs::write(&anon_root, b"blocker").unwrap();
        let anon_app = app_pool_zero(anon_root);
        let (status, bytes, _) = post_json(
            &anon_app,
            "/pdf/to-images",
            &format!(r#"{{"data":"{pdf_b64}","output":"file"}}"#),
        );
        assert_eq!(status, Code::INTERNAL_SERVER_ERROR);
        assert!(String::from_utf8_lossy(&bytes).contains("failed to create directory"));
        std::fs::remove_dir_all(&root).ok();
    }

    /// `ext_of` must map every `FileKind` to a usable extension —
    /// including `Md`, which no endpoint returns but which must still
    /// be a correct mapping.
    ///
    /// `ext_of` должен маппить каждый `FileKind` на пригодное расширение —
    /// включая `Md`, который ни один эндпоинт не выдаёт, но который
    /// обязан остаться корректным маппингом.
    #[test]
    fn ext_of_maps_every_file_kind() {
        assert_eq!(ext_of(FileKind::Jpg), "jpg");
        assert_eq!(ext_of(FileKind::Png), "png");
        assert_eq!(ext_of(FileKind::Bmp), "bmp");
        assert_eq!(ext_of(FileKind::Pdf), "pdf");
        assert_eq!(ext_of(FileKind::Md), "md");
        assert_eq!(ext_of(FileKind::Docx), "docx");
    }

    // ── optional API-key auth + bind scope ─────────────────────────────────

    fn app_with_key(key: &str) -> Router {
        let mut cfg = Config::default();
        cfg.api_key = Some(key.to_string());
        let models = Path::new("models");
        let pool = OcrPool::new(models, 1).expect("initialize OCR pool");
        let pdfium = make_pdfium_in(vec![
            PathBuf::from("pdfium/bin/pdfium.dll"),
            PathBuf::from("pdfium.dll"),
        ]);
        build_app(state_with(cfg, pool, pdfium))
    }

    /// `get` with additional request headers.
    ///
    /// `get` с дополнительными заголовками запроса.
    fn get_hdrs(app: &Router, uri: &str, hdrs: &[(&str, &str)]) -> (Code, Vec<u8>, String) {
        let mut builder = Request::builder().method(Method::GET).uri(uri);
        for (k, v) in hdrs {
            builder = builder.header(*k, *v);
        }
        let req = builder.body(Body::empty()).unwrap();
        futures::executor::block_on(async {
            let resp = app.clone().oneshot(req).await.unwrap();
            let status = resp.status();
            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap_or("").to_string())
                .unwrap_or_default();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec();
            (status, bytes, ct)
        })
    }

    /// `get` with additional headers *and* an optional peer address.
    ///
    /// `peer` is inserted as a `ConnectInfo` extension — the same thing
    /// `into_make_service_with_connect_info` fills in production. Passing
    /// `None` leaves the extension absent — this is the oneshot fail-closed
    /// path (non-local peer, key required) checked by
    /// `auth_index_no_connect_info_fails_closed`.
    ///
    /// `get` с дополнительными заголовками *и* необязательным адресом peer.
    ///
    /// `peer` вставляется как расширение `ConnectInfo` — то же самое, что
    /// заполняет `into_make_service_with_connect_info` в проде. Передача
    /// `None` оставляет расширение отсутствующим — это oneshot fail-closed
    /// путь (нелокальный peer, ключ обязателен), который проверяет
    /// `auth_index_no_connect_info_fails_closed`.
    fn get_peer(
        app: &Router,
        uri: &str,
        peer: Option<SocketAddr>,
        hdrs: &[(&str, &str)],
    ) -> (Code, Vec<u8>, String) {
        let mut builder = Request::builder().method(Method::GET).uri(uri);
        for (k, v) in hdrs {
            builder = builder.header(*k, *v);
        }
        let mut req = builder.body(Body::empty()).unwrap();
        if let Some(addr) = peer {
            req.extensions_mut().insert(ConnectInfo(addr));
        }
        futures::executor::block_on(async {
            let resp = app.clone().oneshot(req).await.unwrap();
            let status = resp.status();
            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap_or("").to_string())
                .unwrap_or_default();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec();
            (status, bytes, ct)
        })
    }

    #[test]
    fn bind_ip_matrix() {
        assert_eq!(bind_ip(Some("k"), false), Ipv4Addr::UNSPECIFIED);
        assert_eq!(bind_ip(Some("k"), true), Ipv4Addr::UNSPECIFIED);
        assert_eq!(bind_ip(None, true), Ipv4Addr::UNSPECIFIED);
        assert_eq!(bind_ip(None, false), Ipv4Addr::LOCALHOST);
    }

    #[test]
    fn scope_label_both_sides() {
        assert!(scope_label(Ipv4Addr::UNSPECIFIED).contains("all interfaces"));
        assert!(scope_label(Ipv4Addr::LOCALHOST).contains("local only"));
    }

    #[test]
    fn config_summary_masks_api_key() {
        let cfg = Config::default();
        let local = config_summary(&cfg);
        assert!(local.contains(&format!("version = {}", env!("CARGO_PKG_VERSION"))));
        assert!(local.contains("port = 12549"));
        assert!(local.contains("bind = только локальный"));
        assert!(local.contains("api_key = не задан"));

        let mut cfg = Config::default();
        cfg.api_key = Some("top-secret".to_string());
        let secured = config_summary(&cfg);
        assert!(secured.contains("api_key = задан"));
        assert!(secured.contains("bind = все интерфейсы"));
        assert!(!secured.contains("top-secret"));
    }

    #[test]
    fn config_lines_one_setting_per_line() {
        let cfg = Config::default();
        let text = config_lines(&cfg);
        let parts: Vec<&str> = text.lines().collect();
        // One line per setting, in the documented order.
        // По одной строке на настройку, в задокументированном порядке.
        assert_eq!(parts.len(), 10);
        assert!(parts[0].starts_with(&format!("version = {}", env!("CARGO_PKG_VERSION"))));
        assert!(parts[1].starts_with("port = "));
        assert!(parts[2].starts_with("file_root = "));
        assert!(parts[3].starts_with("fonts_dir = "));
        assert!(parts[4].starts_with("ocr_models_dir = "));
        assert!(parts[5].starts_with("ocr_pool_size = "));
        assert!(parts[6].starts_with("max_pages = "));
        assert!(parts[7].starts_with("pdf_render_scale = "));
        assert!(parts[8].starts_with("bind = "));
        assert!(parts[9].starts_with("api_key = не задан"));

        // The key itself must never leak into the echo.
        // Сам ключ никогда не должен попадать в эхо.
        let mut cfg = Config::default();
        cfg.api_key = Some("top-secret".to_string());
        let secured = config_lines(&cfg);
        assert!(secured.lines().any(|l| l.starts_with("api_key = задан")));
        assert!(!secured.contains("top-secret"));
    }

    #[test]
    fn const_eq_works() {
        assert!(const_eq("abc", "abc"));
        assert!(const_eq("", ""));
        assert!(!const_eq("abc", "abd"));
        assert!(!const_eq("abc", "abX"));
        assert!(!const_eq("abc", "abcd"));
        assert!(!const_eq("abcd", "abc"));
    }

    #[test]
    fn api_key_from_headers_priority_and_parsing() {
        use axum::http::HeaderValue;
        // X-API-Key wins over a correct Bearer value.
        // X-API-Key побеждает над правильным значением Bearer.
        let mut h = HeaderMap::new();
        h.insert("x-api-key", HeaderValue::from_static(" k1 "));
        h.insert("authorization", HeaderValue::from_static("Bearer k2"));
        assert_eq!(api_key_from_headers(&h).as_deref(), Some("k1"));

        // The Bearer scheme is case-insensitive; the value is trimmed.
        // Схема Bearer нечувствительна к регистру, значение обрезается.
        let mut h = HeaderMap::new();
        h.insert("authorization", HeaderValue::from_static("bearer  k2  "));
        assert_eq!(api_key_from_headers(&h).as_deref(), Some("k2"));

        // Bare "Bearer" (no value) → treated as absent.
        // Голый "Bearer" (без значения) → считается отсутствующим.
        let mut h = HeaderMap::new();
        h.insert("authorization", HeaderValue::from_static("Bearer"));
        assert!(api_key_from_headers(&h).is_none());

        // Another scheme (Basic) — not an API key.
        // Другая схема (Basic) — это не API-ключ.
        let mut h = HeaderMap::new();
        h.insert("authorization", HeaderValue::from_static("Basic dXNlcjpwYXNz"));
        assert!(api_key_from_headers(&h).is_none());

        // Empty values → treated as absent.
        // Пустые значения → считаются отсутствующими.
        let mut h = HeaderMap::new();
        h.insert("x-api-key", HeaderValue::from_static("   "));
        h.insert("authorization", HeaderValue::from_static("Bearer   "));
        assert!(api_key_from_headers(&h).is_none());

        // No headers at all → no key.
        // Заголовков вообще нет → ключ отсутствует.
        assert!(api_key_from_headers(&HeaderMap::new()).is_none());

        // Non-UTF-8 header values — invalid header strings → no key.
        // Не-UTF-8 значения заголовков — некорректные строки заголовка → ключ отсутствует.
        let mut h = HeaderMap::new();
        h.insert("x-api-key", axum::http::HeaderValue::from_bytes(b"bad\xff").unwrap());
        h.insert(
            "authorization",
            axum::http::HeaderValue::from_bytes(b"Bearer bad\xff").unwrap(),
        );
        assert!(api_key_from_headers(&h).is_none());
    }

    #[test]
    fn auth_missing_key_is_401_json() {
        let app = app_with_key("secret");
        let (status, bytes, ct) = get_hdrs(&app, "/", &[]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(ct.starts_with("application/json"), "ct={ct}");
        let body = String::from_utf8_lossy(&bytes).to_string();
        assert!(body.contains("API key is missing"), "{body}");
        assert!(body.contains("X-API-Key"), "{body}");
    }

    #[test]
    fn auth_wrong_key_is_401_json() {
        let app = app_with_key("secret");
        let (status, bytes, ct) = get_hdrs(&app, "/", &[("X-API-Key", "nope")]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(ct.starts_with("application/json"), "ct={ct}");
        let body = String::from_utf8_lossy(&bytes).to_string();
        assert!(body.contains("invalid API key"), "{body}");

        // A wrong Bearer value is rejected the same way.
        // Неверное значение Bearer отклоняется тем же способом.
        let (status, bytes, _) = get_hdrs(&app, "/", &[("Authorization", "Bearer nope")]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid API key"));
    }

    #[test]
    fn auth_x_api_key_wins_over_bearer() {
        let app = app_with_key("good");
        // X-API-Key is checked first: a wrong one must be rejected, even if the
        // Bearer value is correct.
        // X-API-Key проверяется первым: неверный должен отклоняться, даже если
        // значение Bearer верное.
        let (status, bytes, _) = get_hdrs(
            &app,
            "/",
            &[("X-API-Key", "bad"), ("Authorization", "Bearer good")],
        );
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid API key"));
    }

    #[test]
    fn auth_correct_key_passes() {
        let app = app_with_key("secret");
        let (status, bytes, ct) = get_hdrs(&app, "/", &[("X-API-Key", "secret")]);
        assert_eq!(status, Code::OK);
        assert!(ct.starts_with("application/json"), "ct={ct}");
        let body = String::from_utf8_lossy(&bytes).to_string();
        assert!(body.contains("endpoints"), "{body}");

        // The Bearer scheme works too.
        // Схема Bearer тоже работает.
        let (status, bytes, _) = get_hdrs(&app, "/", &[("Authorization", "Bearer secret")]);
        assert_eq!(status, Code::OK);
        assert!(String::from_utf8_lossy(&bytes).contains("endpoints"));
    }

    #[test]
    fn auth_index_open_for_loopback_without_key() {
        let app = app_with_key("secret");
        // Local (loopback) peer, no key → the `/` index is public.
        // Локальный (loopback) peer, ключа нет → индекс `/` публичен.
        let loopback = "127.0.0.1:80".parse::<SocketAddr>().unwrap();
        let (status, bytes, ct) = get_peer(&app, "/", Some(loopback), &[]);
        assert_eq!(status, Code::OK, "loopback + no key must be 200");
        assert!(ct.starts_with("application/json"), "ct={ct}");
        let body = String::from_utf8_lossy(&bytes).to_string();
        assert!(body.contains("endpoints"), "{body}");
    }

    #[test]
    fn auth_index_loopback_still_rejects_wrong_key() {
        let app = app_with_key("secret");
        // The loopback exemption applies only to an *absent* key: a wrong key is
        // still checked and rejected, even from a local interface.
        // Loopback-исключение — только для *отсутствующего* ключа: неверный ключ
        // всё равно проверяется и отклоняется, даже с локального интерфейса.
        let loopback = "127.0.0.1:80".parse::<SocketAddr>().unwrap();
        let (status, bytes, _) = get_peer(&app, "/", Some(loopback), &[("X-API-Key", "nope")]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid API key"));
    }

    #[test]
    fn auth_index_remote_requires_key() {
        let app = app_with_key("secret");
        // A non-local peer without a key → the exemption does not apply;
        // the standard 401 "API key is missing" is returned.
        // Нелокальный peer без ключа → исключение не действует;
        // возвращается стандартный 401 «отсутствует API-ключ».
        let remote = "192.168.1.50:5000".parse::<SocketAddr>().unwrap();
        let (status, bytes, _) = get_peer(&app, "/", Some(remote), &[]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(String::from_utf8_lossy(&bytes).contains("API key is missing"));

        // The same non-local peer *with* a correct key — allowed.
        // Тот же нелокальный peer *с* верным ключом — разрешён.
        let (status, bytes, _) =
            get_peer(&app, "/", Some(remote), &[("X-API-Key", "secret")]);
        assert_eq!(status, Code::OK);
        assert!(String::from_utf8_lossy(&bytes).contains("endpoints"));
    }

    #[test]
    fn auth_index_remote_rejects_wrong_key() {
        let app = app_with_key("secret");
        // A non-loopback peer with a wrong key → 401 invalid key.
        // Не-loopback-пир с неверным ключом → 401 неверный ключ.
        let remote = "192.168.1.50:5000".parse::<SocketAddr>().unwrap();
        let (status, bytes, _) = get_peer(&app, "/", Some(remote), &[("X-API-Key", "nope")]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(String::from_utf8_lossy(&bytes).contains("invalid API key"));
    }

    #[test]
    fn auth_index_no_connect_info_fails_closed() {
        let app = app_with_key("secret");
        // A request without the `ConnectInfo` extension (e.g. behind a proxy
        // that strips it, or a direct oneshot call) counts as non-local:
        // the local exemption does not apply, and a missing key gives 401.
        // Запрос без расширения `ConnectInfo` (напр. за прокси, который
        // его вырезает, или прямой oneshot-вызов) считается нелокальным:
        // локальное исключение не действует, и отсутствие ключа даёт 401.
        let (status, bytes, _) = get_peer(&app, "/", None, &[]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(String::from_utf8_lossy(&bytes).contains("API key is missing"));
    }

    // ── embedded web UI ────────────────────────────────────────────────────

    /// GET, returning the response `Location` header value (if any).
    ///
    /// GET, возвращающий значение заголовка ответа `Location` (если есть).
    fn get_location(app: &Router, uri: &str) -> Option<String> {
        let req = Request::builder().method(Method::GET).uri(uri).body(Body::empty()).unwrap();
        futures::executor::block_on(async {
            let resp = app.clone().oneshot(req).await.unwrap();
            resp.headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        })
    }

    /// `post_json` with additional request headers.
    ///
    /// `post_json` с дополнительными заголовками запроса.
    fn post_json_hdrs(
        app: &Router,
        path: &str,
        body: &str,
        hdrs: &[(&str, &str)],
    ) -> (Code, Vec<u8>, String) {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        for (k, v) in hdrs {
            builder = builder.header(*k, *v);
        }
        let req = builder.body(Body::from(body.to_string())).unwrap();
        futures::executor::block_on(async {
            let resp = app.clone().oneshot(req).await.unwrap();
            let status = resp.status();
            let ct = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap_or("").to_string())
                .unwrap_or_default();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec();
            (status, bytes, ct)
        })
    }

    #[test]
    fn ui_shell_path_matrix() {
        assert!(ui_shell_path("/ui"));
        assert!(ui_shell_path("/ui/"));
        assert!(ui_shell_path("/ui/app.js"));
        assert!(ui_shell_path("/ui/style.css"));
        // Everything else is *not* a UI shell.
        // Всё остальное — *не* оболочка UI.
        assert!(!ui_shell_path("/"));
        assert!(!ui_shell_path("/health"));
        assert!(!ui_shell_path("/pdf/to-image"));
        assert!(!ui_shell_path("/ui/nope"));
        assert!(!ui_shell_path("/ui/app.js/map"));
    }

    #[test]
    fn ui_routes_serve_embedded_assets() {
        let app = app();

        let (status, bytes, ct) = get(&app, "/ui/");
        assert_eq!(status, Code::OK);
        assert!(ct.starts_with("text/html; charset=utf-8"), "ct={ct}");
        assert_eq!(String::from_utf8_lossy(&bytes), UI_INDEX_HTML);

        let (status, bytes, ct) = get(&app, "/ui/app.js");
        assert_eq!(status, Code::OK);
        assert!(ct.starts_with("application/javascript; charset=utf-8"), "ct={ct}");
        assert_eq!(String::from_utf8_lossy(&bytes), UI_APP_JS);

        let (status, bytes, ct) = get(&app, "/ui/style.css");
        assert_eq!(status, Code::OK);
        assert!(ct.starts_with("text/css; charset=utf-8"), "ct={ct}");
        assert_eq!(String::from_utf8_lossy(&bytes), UI_STYLE_CSS);
    }

    #[test]
    fn ui_bare_path_redirects_to_slash() {
        let app = app();
        let (status, bytes, _ct) = get(&app, "/ui");
        assert_eq!(status, Code::MOVED_PERMANENTLY);
        assert!(!bytes.is_empty());
        assert_eq!(get_location(&app, "/ui"), Some("/ui/".to_string()));
    }

    #[test]
    fn ui_unknown_path_is_404_json() {
        let app = app();
        let (status, bytes, ct) = get(&app, "/ui/nope");
        assert_eq!(status, Code::NOT_FOUND);
        assert!(ct.starts_with("application/json"), "ct={ct}");
        let body = String::from_utf8_lossy(&bytes).to_string();
        assert!(body.contains("unknown UI path"), "{body}");
    }

    #[test]
    fn ui_shell_public_with_key_but_data_endpoints_still_protected() {
        let app = app_with_key("secret");

        // All shell paths are reachable without a key.
        // Все пути оболочки доступны без ключа.
        for uri in ["/ui/", "/ui/app.js", "/ui/style.css"] {
            let (status, _bytes, _ct) = get(&app, uri);
            assert_eq!(status, Code::OK, "uri={uri}");
        }
        let (status, _bytes, _ct) = get(&app, "/ui");
        assert_eq!(status, Code::MOVED_PERMANENTLY);

        // A data endpoint without a key → 401 JSON (auth still works).
        // Data-эндпоинт без ключа → 401 JSON (аутентификация всё равно работает).
        let (status, bytes, ct) =
            post_json_hdrs(&app, "/pdf/info", r#"{"file":"missing.pdf"}"#, &[]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(ct.starts_with("application/json"), "ct={ct}");
        assert!(String::from_utf8_lossy(&bytes).contains("API key is missing"));

        // The barcode endpoint is protected the same way.
        // Эндпоинт штрихкодов защищён тем же образом.
        let (status, _, ct) =
            post_json_hdrs(&app, "/barcode/read", r#"{"file":"missing.png"}"#, &[]);
        assert_eq!(status, Code::UNAUTHORIZED);
        assert!(ct.starts_with("application/json"), "ct={ct}");

        // The same request with a correct key passes auth and reaches the
        // handler: the (non-existent) temp file then yields a 404, proving
        // the request went through the middleware.
        // Тот же запрос с верным ключом проходит аутентификацию и доходит
        // до хендлера: (несуществующий) временный файл затем даёт 404, что
        // доказывает прохождение запроса через middleware.
        let (status, bytes, ct) = post_json_hdrs(
            &app,
            "/pdf/info",
            r#"{"file":"missing.pdf"}"#,
            &[("X-API-Key", "secret")],
        );
        assert_eq!(status, Code::NOT_FOUND, "body={}", String::from_utf8_lossy(&bytes));
        assert!(ct.starts_with("application/json"), "ct={ct}");
    }

    #[test]
    fn auth_health_stays_open() {
        let app = app_with_key("secret");
        let (status, _, _) = get_hdrs(&app, "/health", &[]);
        assert_eq!(status, Code::OK);
    }

    // ── Windows service glue: pure, platform-portable helpers ──────────────
    // ── Клей Windows-службы: чистые платформенно-переносимые хелперы ───────

    #[test]
    fn service_name_is_docworks() {
        assert_eq!(SERVICE_NAME, "DocWorks");
    }

    #[test]
    fn parse_cli_mode_matrix() {
        let args = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_cli_mode(&[]), None);
        assert_eq!(parse_cli_mode(&args(&["docworks"])), None);
        assert_eq!(
            parse_cli_mode(&args(&["docworks", "--install"])),
            Some(CliMode::Install)
        );
        assert_eq!(
            parse_cli_mode(&args(&["docworks", "--uninstall"])),
            Some(CliMode::Uninstall)
        );
        // `--install` wins when both are present, in any order.
        // `--install` побеждает, если оба присутствуют, в любом порядке.
        assert_eq!(
            parse_cli_mode(&args(&["docworks", "--uninstall", "--install"])),
            Some(CliMode::Install)
        );
        assert_eq!(
            parse_cli_mode(&args(&["docworks", "--install", "--uninstall"])),
            Some(CliMode::Install)
        );
        // Unknown arguments are ignored; the service name is one of them.
        // Неизвестные аргументы игнорируются; имя службы — один из них.
        assert_eq!(parse_cli_mode(&args(&["docworks", "DocWorks"])), None);
        assert_eq!(
            parse_cli_mode(&args(&["docworks", "--port", "12549", "--install"])),
            Some(CliMode::Install)
        );
    }

    #[test]
    fn is_service_invocation_only_at_index_1() {
        let args = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!is_service_invocation(&[]));
        assert!(!is_service_invocation(&args(&["docworks"])));
        assert!(!is_service_invocation(&args(&["docworks", "OtherService"])));
        assert!(is_service_invocation(&args(&["docworks", SERVICE_NAME])));
        // The SCM contract: only argument 1 carries the service name.
        // Контракт SCM: только аргумент 1 несёт имя службы.
        assert!(!is_service_invocation(&args(&["docworks", "x", SERVICE_NAME])));
    }

    #[test]
    fn log_file_path_matrix() {
        let _env = ENV_LOCK.lock().unwrap();
        let base = std::path::Path::new("C:/svc");
        let default = base.join("logs").join("docworks.log");

        unsafe {
            std::env::remove_var("DOCWORKS_LOG_FILE");
            assert_eq!(log_file_path(base), default);

            // Whitespace edges are trimmed; the trimmed value is used.
            // Пробельные края обрезаются; используется обрезанное значение.
            std::env::set_var("DOCWORKS_LOG_FILE", "  /tmp/dw.log  ");
            assert_eq!(log_file_path(base), std::path::PathBuf::from("/tmp/dw.log"));

            // A blank (whitespace-only) value counts as unset.
            // Простое (только пробелы) значение считается незаданным.
            std::env::set_var("DOCWORKS_LOG_FILE", "   ");
            assert_eq!(log_file_path(base), default);

            std::env::remove_var("DOCWORKS_LOG_FILE");
        }
    }

    /// `init_tracing(Some(..))` must create the log file along with any
    /// missing parent directories (covering both `mirror_stderr=false` —
    /// console, file only — and `mirror_stderr=true` — service, file + stderr),
    /// and when the file cannot be opened (parent is a plain file) fall back
    /// to the stderr subscriber instead of panicking.
    ///
    /// `init_tracing(Some(..))` должна создать файл лога вместе с недостающими
    /// родительскими каталогами (накрывая оба случая `mirror_stderr=false` —
    /// консоль, только файл — и `mirror_stderr=true` — служба, файл + stderr),
    /// а при невозможности открытия файла (родитель — обычный файл) перейти на
    /// stderr-подписчика вместо паники.
    #[test]
    fn init_tracing_file_paths() {
        // The success path: non-existent nested directories are created,
        // the file is opened in append mode.
        // Успешный путь: несуществующие вложенные каталоги создаются,
        // файл открывается в режиме дозаписи.
        let dir = std::env::temp_dir().join(format!(
            "dw-init-tracing-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).ok();
        let file = dir.join("nested").join("sub").join("out.log");
        // Console mode: file only (no stderr mirror).
        // Консольный режим: только файл (без дублирования в stderr).
        init_tracing(Some(&file), false);
        assert!(file.exists(), "the log file must be created (including parents)");
        // Service mode: file + stderr mirror.
        // Режим службы: файл + дублирование в stderr.
        init_tracing(Some(&dir.join("mirror.log")), true);
        assert!(dir.join("mirror.log").exists());
        std::fs::remove_dir_all(&dir).ok();

        // The fallback path: the parent directory is a *file*, so
        // both `create_dir_all` and opening the file fail — the function must
        // still finish without panicking.
        // Путь fallback: родительский каталог — *файл*, поэтому
        // И `create_dir_all`, и открытие файла падают — функция должна
        // всё равно завершиться без паники.
        let blocker = std::env::temp_dir().join(format!(
            "dw-init-tracing-blocker-{}",
            std::process::id()
        ));
        std::fs::write(&blocker, b"blocker").unwrap();
        init_tracing(Some(&blocker.join("impossible.log")), true);
        assert!(!blocker.join("impossible.log").exists());
        std::fs::remove_file(&blocker).ok();
    }

    // ── Windows only: glue (compile checks and pure-part logic) ────────────
    // ── Только Windows: клей (проверки компиляции и логики чистых частей) ───

    #[cfg(windows)]
    #[test]
    fn service_info_fields() {
        let info = service_info();
        assert_eq!(info.name, std::ffi::OsString::from("DocWorks"));
        assert_eq!(
            info.display_name,
            std::ffi::OsString::from("DocWorks — локальная обработка документов")
        );
        assert_eq!(info.service_type, ServiceType::OWN_PROCESS);
        assert_eq!(
            info.start_type,
            windows_service::service::ServiceStartType::AutoStart
        );
        assert_eq!(
            info.error_control,
            windows_service::service::ServiceErrorControl::Normal
        );
        let exe = std::env::current_exe()
            .unwrap_or_else(|_| PathBuf::from("docworks.exe"));
        assert_eq!(info.executable_path, exe);
        // The service name is passed as a launch argument so that the SCM
        // command line makes `argv[1] == SERVICE_NAME` — this is how `main()`
        // picks the service branch (see `is_service_invocation`).
        // Имя службы передаётся как аргумент запуска, чтобы командная строка
        // SCM делала `argv[1] == SERVICE_NAME` — так `main()` выбирает
        // служебную ветку (см. `is_service_invocation`).
        assert_eq!(
            info.launch_arguments,
            vec![std::ffi::OsString::from("DocWorks")]
        );
        assert!(info.dependencies.is_empty());
        assert!(info.account_name.is_none());
        assert!(info.account_password.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn is_not_installed_detects_error_1060() {
        // The SCM reports ERROR_SERVICE_DOES_NOT_EXIST inside the
        // `windows_service::Error::Winapi(io::Error)` wrapper.
        // SCM отдаёт ERROR_SERVICE_DOES_NOT_EXIST в обёртке
        // `windows_service::Error::Winapi(io::Error)`.
        let not_found =
            windows_service::Error::Winapi(std::io::Error::from_raw_os_error(1060));
        let err: &(dyn std::error::Error + 'static) = &not_found;
        assert!(is_not_installed(err));

        // Any other Win32 code is *not* "service not installed".
        // Любой другой Win32-код — *не* «службы нет».
        let other =
            windows_service::Error::Winapi(std::io::Error::from_raw_os_error(1061));
        let err: &(dyn std::error::Error + 'static) = &other;
        assert!(!is_not_installed(err));

        // A raw io error (without the windows-service wrapper) does not match either.
        // Сырая io-ошибка (без обёртки windows-service) тоже не совпадает.
        let raw = std::io::Error::new(std::io::ErrorKind::Other, "no win32 code");
        let err: &(dyn std::error::Error + 'static) = &raw;
        assert!(!is_not_installed(err));
    }
}
