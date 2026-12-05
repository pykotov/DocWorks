"use strict";

/* ───────────────────────────── i18n ───────────────────────────── */

// RU strings when the browser language is Russian, EN otherwise.
// RU, если язык браузера русский, иначе EN.
const I18N = {
  ru: {
    // static UI strings / статичные строки интерфейса
    title: "DocWorks — веб-интерфейс",
    brand_sub: "локальная обработка документов",
    nav_aria: "Разделы",
    tab_status: "Статус",
    tab_images: "Изображения",
    tab_text: "Текст",
    tab_files: "Файлы",
    status_h1: "Подключение",
    status_hint1: "Интерфейс общается с сервисом по базовому URL. API-ключ хранится только в этом браузере (localStorage) и отправляется в заголовке <code>X-API-Key</code>. Ключ нужен, если сервис запущен с <code>DOCWORKS_API_KEY</code>.",
    label_base: "Базовый URL",
    ph_base: "пусто = адрес этой страницы",
    label_key: "API-ключ",
    ph_key: "нужен при DOCWORKS_API_KEY",
    btn_save: "Сохранить",
    btn_check: "Проверить соединение",
    status_about: "О сервисе",
    status_hint2: "Эта страница — публичная оболочка: её можно открыть без ключа, но все операции выполняются сервисом и при включённой аутентификации требуют ключ. Файлы, загруженные этой сессией, видны во вкладке «Файлы»; при закрытии вкладки группа временных файлов удаляется (best effort, если сервис ещё доступен).",
    file: "Файл",
    no_file: "Файл ещё не загружен.",
    file_not_selected: "Файл ещё не выбран.",
    file_sep: " · ",
    kib: "КиБ",
    btn_info: "Информация",
    pdf_page_h3: "Страница → изображение",
    label_page: "Страница",
    label_format: "Формат",
    label_width: "Ширина",
    label_height: "Высота",
    label_quality: "Качество",
    ph_auto: "авто",
    btn_render: "Отрисовать",
    pdf_pages_h3: "Все страницы → изображения",
    pdf_pages_hint: "Количество страниц ограничивает <code>DOCWORKS_MAX_PAGES</code> сервиса.",
    keep_ratio: "Сохранять пропорции",
    btn_convert: "Конвертировать",
    page_cap: "стр. {page} · {w}×{h}",
    img_resize_h3: "Масштабировать",
    fmt_same: "как во входном",
    ph_quality: "авто (JPG)",
    btn_resize: "Масштабировать",
    imgpdf_h3: "Изображения → PDF",
    imgpdf_hint: "Каждое изображение становится отдельной страницей; порядок — как в списке ниже.",
    label_files: "Файлы",
    label_size: "Размер",
    label_margin: "Поля, мм",
    btn_buildpdf: "Собрать PDF",
    chip_up: "выше",
    chip_down: "ниже",
    chip_remove: "убрать",
    md_h3: "Markdown → PDF",
    ph_md: "# Заголовок\n\nТекст в формате Markdown…",
    btn_topdf: "В PDF",
    docx_h3: "DOCX → текст / Markdown",
    label_docx: "Файл .docx",
    docx_hint: "Файл ещё не выбран (передаётся напрямую, без временной загрузки).",
    btn_totext: "В текст",
    btn_tomd: "В Markdown",
    btn_copy: "Копировать",
    btn_download: "Скачать",
    btn_delete: "Удалить",
    ocr_h2: "OCR",
    label_ocrfile: "Файл (изображение или PDF)",
    label_pages: "Страницы",
    ph_pages: "все (напр. 1,3,5)",
    btn_recognize: "Распознать",
    btn_dltxt: "Скачать .txt",
    ocr_progress: "Распознаю… (при занятом OCR-пуле — автоматические повторы с паузой 2 с)",
    tab_barcode: "Штрихкоды",
    barcode_h2: "Штрихкоды и QR",
    barcode_hint: "Офлайн-распознавание (zedbar, чистый Rust). Изображение (JPG/PNG/BMP) или PDF — до <code>DOCWORKS_MAX_PAGES</code> страниц за запрос.",
    label_formats: "Форматы",
    ph_formats: "все (напр. qr,code128,ean13)",
    btn_readcodes: "Прочитать коды",
    bc_empty: "Коды не найдены.",
    th_page: "Стр.",
    th_type: "Тип",
    th_value: "Значение",
    th_bbox: "Границы",
    toast_bc_done: "Готово: найдено кодов — {n}.",
    bc_noresult: "Сначала прочитайте коды.",
    files_h2: "Файлы этой сессии",
    files_hint1: "Здесь только файлы, загруженные этим браузером (группа <code id=\"files-group\"></code>). У сервиса нет перечисления каталога: имена файлов сгенерированы криптографически (unguessable), доступны только download/delete/clean по точному имени.",
    files_empty: "Пока пусто — загрузите файл на любой вкладке.",
    th_name: "Имя",
    btn_deletegroup: "Удалить всю группу",
    foot: "DocWorks · полностью офлайн · <a href=\"/\" target=\"_blank\" rel=\"noopener\">JSON API</a>",
    info_pages: "Страницы",
    info_pdf_version: "Версия PDF",
    info_page_size: "Размер страницы (pt)",
    info_orientation: "Ориентация",
    info_paper: "Формат бумаги",
    info_filesize: "Размер файла",

    // dynamic messages / динамические сообщения
    err_auth: "401 — API-ключ не задан или неверен: {detail}",
    err_no_response: "нет ответа от сервиса: {detail}",
    toast_503: "OCR-пул занят — повтор через 2 с (попытка {n})",
    err_http: "сервис ответил {status}",
    toast_saved: "Настройки сохранены.",
    toast_ok_service: "Сервис работает.",
    err_no_pdf: "сначала выберите PDF-файл",
    err_no_image: "сначала выберите изображение",
    err_wh: "укажите ширину и/или высоту",
    err_no_img: "выберите хотя бы одно изображение",
    err_no_md: "сначала введите Markdown-текст",
    err_no_docx: "сначала выберите .docx-файл",
    err_convert_first: "Сначала сконвертируйте документ.",
    toast_copied: "Скопировано в буфер обмена.",
    err_clipboard: "Буфер обмена недоступен (ограничения браузера).",
    err_no_ocrfile: "сначала выберите файл (изображение или PDF)",
    toast_ocr_done: "Готово: страниц — {n}.",
    err_no_ocrtext: "Пока нет распознанного текста.",
    toast_group_cleaned: "Группа временных файлов удалена.",
    err_read_file: "не удалось прочитать файл {name}",
  },
  en: {
    // static UI strings / статичные строки интерфейса
    title: "DocWorks — web interface",
    brand_sub: "local document processing",
    nav_aria: "Sections",
    tab_status: "Status",
    tab_images: "Images",
    tab_text: "Text",
    tab_files: "Files",
    status_h1: "Connection",
    status_hint1: "The interface talks to the service via the base URL. The API key is stored only in this browser (localStorage) and sent in the <code>X-API-Key</code> header. The key is required when the service runs with <code>DOCWORKS_API_KEY</code>.",
    label_base: "Base URL",
    ph_base: "empty = this page's address",
    label_key: "API key",
    ph_key: "required with DOCWORKS_API_KEY",
    btn_save: "Save",
    btn_check: "Check connection",
    status_about: "About the service",
    status_hint2: "This page is a public shell: it can be opened without a key, but all operations are performed by the service and require a key when authentication is enabled. Files uploaded by this session are listed in the “Files” tab; when the tab is closed the temp-file group is removed (best effort, if the service is still reachable).",
    file: "File",
    no_file: "No file loaded yet.",
    file_not_selected: "No file selected yet.",
    file_sep: " · ",
    kib: "KiB",
    btn_info: "Info",
    pdf_page_h3: "Page → image",
    label_page: "Page",
    label_format: "Format",
    label_width: "Width",
    label_height: "Height",
    label_quality: "Quality",
    ph_auto: "auto",
    btn_render: "Render",
    pdf_pages_h3: "All pages → images",
    pdf_pages_hint: "The page count is limited by the service's <code>DOCWORKS_MAX_PAGES</code>.",
    keep_ratio: "Keep aspect ratio",
    btn_convert: "Convert",
    page_cap: "p. {page} · {w}×{h}",
    img_resize_h3: "Resize",
    fmt_same: "same as input",
    ph_quality: "auto (JPG)",
    btn_resize: "Resize",
    imgpdf_h3: "Images → PDF",
    imgpdf_hint: "Each image becomes a separate page; the order is as in the list below.",
    label_files: "Files",
    label_size: "Size",
    label_margin: "Margin, mm",
    btn_buildpdf: "Build PDF",
    chip_up: "up",
    chip_down: "down",
    chip_remove: "remove",
    md_h3: "Markdown → PDF",
    ph_md: "# Heading\n\nMarkdown text…",
    btn_topdf: "To PDF",
    docx_h3: "DOCX → text / Markdown",
    label_docx: ".docx file",
    docx_hint: "No file selected yet (sent directly, without a temp upload).",
    btn_totext: "To text",
    btn_tomd: "To Markdown",
    btn_copy: "Copy",
    btn_download: "Download",
    btn_delete: "Delete",
    ocr_h2: "OCR",
    label_ocrfile: "File (image or PDF)",
    label_pages: "Pages",
    ph_pages: "all (e.g. 1,3,5)",
    btn_recognize: "Recognize",
    btn_dltxt: "Download .txt",
    ocr_progress: "Recognizing… (if the OCR pool is busy — automatic retries with a 2 s pause)",
    tab_barcode: "Barcodes",
    barcode_h2: "Barcodes & QR",
    barcode_hint: "Offline recognition (zedbar, pure Rust). An image (JPG/PNG/BMP) or a PDF — up to <code>DOCWORKS_MAX_PAGES</code> pages per request.",
    label_formats: "Formats",
    ph_formats: "all (e.g. qr,code128,ean13)",
    btn_readcodes: "Read codes",
    bc_empty: "No codes found.",
    th_page: "Page",
    th_type: "Type",
    th_value: "Value",
    th_bbox: "Bounds",
    toast_bc_done: "Done: codes found — {n}.",
    bc_noresult: "Read codes first.",
    files_h2: "Files of this session",
    files_hint1: "Only files uploaded by this browser (group <code id=\"files-group\"></code>). The service has no directory listing: file names are generated cryptographically (unguessable); only download/delete/clean by exact name are available.",
    files_empty: "Empty so far — upload a file on any tab.",
    th_name: "Name",
    btn_deletegroup: "Delete the whole group",
    foot: "DocWorks · fully offline · <a href=\"/\" target=\"_blank\" rel=\"noopener\">JSON API</a>",
    info_pages: "Pages",
    info_pdf_version: "PDF version",
    info_page_size: "Page size (pt)",
    info_orientation: "Orientation",
    info_paper: "Paper size",
    info_filesize: "File size",

    // dynamic messages / динамические сообщения
    err_auth: "401 — API key is not set or is invalid: {detail}",
    err_no_response: "no response from the service: {detail}",
    toast_503: "OCR pool busy — retry in 2 s (attempt {n})",
    err_http: "service answered {status}",
    toast_saved: "Settings saved.",
    toast_ok_service: "Service is up.",
    err_no_pdf: "select a PDF file first",
    err_no_image: "select an image first",
    err_wh: "specify width and/or height",
    err_no_img: "select at least one image",
    err_no_md: "enter Markdown text first",
    err_no_docx: "select a .docx file first",
    err_convert_first: "Convert the document first.",
    toast_copied: "Copied to clipboard.",
    err_clipboard: "Clipboard unavailable (browser restriction).",
    err_no_ocrfile: "select a file first (image or PDF)",
    toast_ocr_done: "Done: pages — {n}.",
    err_no_ocrtext: "No recognized text yet.",
    toast_group_cleaned: "Temp-file group deleted.",
    err_read_file: "failed to read file {name}",
  },
};

// Active locale: RU when any browser language starts with "ru", EN otherwise.
// Активный язык: RU, если хотя бы один язык браузера начинается с "ru", иначе EN.
const LANG = (navigator.languages || [navigator.language || "en"])
  .some((l) => typeof l === "string" && l.toLowerCase().startsWith("ru")) ? "ru" : "en";
const DICT = I18N[LANG];

// Translate a key; "{name}" placeholders are replaced from vars.
// Перевод по ключу; плейсхолдеры "{имя}" заменяются из vars.
function t(key, vars) {
  let s = DICT[key] !== undefined ? DICT[key] : (I18N.en[key] !== undefined ? I18N.en[key] : key);
  if (vars) {
    for (const [k, v] of Object.entries(vars)) {
      s = s.split("{" + k + "}").join(String(v));
    }
  }
  return s;
}

// Apply the dictionary to the static markup (data-i18n, data-i18n-html,
// data-i18n-ph, data-i18n-aria) and set <html lang> and <title>.
// Применяет словарь к статичной разметке (data-i18n, data-i18n-html,
// data-i18n-ph, data-i18n-aria), а также выставляет <html lang> и <title>.
function applyI18n() {
  for (const el of document.querySelectorAll("[data-i18n]")) {
    const key = el.getAttribute("data-i18n");
    if (DICT[key] !== undefined) el.textContent = DICT[key];
  }
  for (const el of document.querySelectorAll("[data-i18n-html]")) {
    const key = el.getAttribute("data-i18n-html");
    if (DICT[key] !== undefined) el.innerHTML = DICT[key];
  }
  for (const el of document.querySelectorAll("[data-i18n-ph]")) {
    const key = el.getAttribute("data-i18n-ph");
    if (DICT[key] !== undefined) el.setAttribute("placeholder", DICT[key]);
  }
  for (const el of document.querySelectorAll("[data-i18n-aria]")) {
    const key = el.getAttribute("data-i18n-aria");
    if (DICT[key] !== undefined) el.setAttribute("aria-label", DICT[key]);
  }
  document.documentElement.lang = LANG;
  document.title = DICT.title;
}

/* ────────────────────────── utilities ────────────────────────── */

const $ = (id) => document.getElementById(id);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

class AuthError extends Error {}

let toastTimer = null;
function toast(msg, kind = "info") {
  const el = $("toast");
  el.textContent = msg;
  el.className = "show " + kind;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.className = ""; }, 6000);
}

async function errorText(resp) {
  try {
    const j = await resp.json();
    if (j && j.error) return String(j.error);
  } catch { /* not JSON */ }
  return "HTTP " + resp.status;
}

function onAuthError(detail) {
  toast(t("err_auth", { detail: detail }), "error");
  showTab("status");
  setTimeout(() => $("dw-key").focus(), 60);
}

function showTab(name) {
  for (const b of document.querySelectorAll(".tab")) {
    b.classList.toggle("active", b.dataset.tab === name);
  }
  for (const p of document.querySelectorAll(".panel")) {
    p.classList.toggle("active", p.id === "tab-" + name);
  }
}

function bindTabs() {
  for (const b of document.querySelectorAll(".tab")) {
    b.addEventListener("click", () => showTab(b.dataset.tab));
  }
}

// Numeric value of an input; null when empty or non-positive.
// Числовое значение поля; null, если пусто или не больше нуля.
function optNum(el) {
  const v = Number(el.value);
  return Number.isFinite(v) && v > 0 ? v : null;
}

// Numeric value of an input; null when empty. (allows 0)
// Числовое значение поля; null, если пусто. (допускает 0)
function optNumZero(el) {
  const v = Number(el.value);
  return Number.isFinite(v) ? v : null;
}

function fileinfoLabel(el, file) {
  el.textContent = file
    ? file.name + t("file_sep") + (file.size / 1024).toFixed(1) + " " + t("kib")
    : t("file_not_selected");
}

// Read a File as base64 (no data-URL prefix).
// Читает File как base64 (без префикса data-URL).
function fileToB64(file) {
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => {
      const s = String(r.result);
      resolve(s.slice(s.indexOf(",") + 1));
    };
    r.onerror = () => reject(new Error(t("err_read_file", { name: file.name })));
    r.readAsDataURL(file);
  });
}

function b64ToBytes(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

function extOfMime(mime) {
  if (mime.includes("png")) return "png";
  if (mime.includes("bmp")) return "bmp";
  if (mime.includes("pdf")) return "pdf";
  if (mime.includes("markdown")) return "md";
  return "jpg";
}

function downloadBlob(blob, filename) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 30000);
}

function downloadText(text, filename) {
  downloadBlob(new Blob([text], { type: "text/plain;charset=utf-8" }), filename);
}

function clearContainer(el) {
  el.innerHTML = "";
  el.hidden = false;
}

function imagePreview(container, bytes, mime, filename) {
  clearContainer(container);
  const url = URL.createObjectURL(new Blob([bytes], { type: mime }));
  const img = document.createElement("img");
  img.src = url;
  const a = document.createElement("a");
  a.className = "btn";
  a.href = url;
  a.download = filename;
  a.textContent = t("btn_download");
  container.append(img, a);
}

function pdfPreview(container, bytes, filename) {
  clearContainer(container);
  const url = URL.createObjectURL(new Blob([bytes], { type: "application/pdf" }));
  const frame = document.createElement("iframe");
  frame.className = "pdf-frame";
  frame.src = url;
  const a = document.createElement("a");
  a.className = "btn";
  a.href = url;
  a.download = filename;
  a.textContent = t("btn_download");
  container.append(frame, a);
}

// Run an async action with button disabling and toast on failure.
// Запускает асинхронное действие с блокировкой кнопки и toast при ошибке.
async function run(btn, fn) {
  if (btn) btn.disabled = true;
  try {
    await fn();
  } catch (e) {
    if (!(e instanceof AuthError)) {
      toast(e && e.message ? e.message : String(e), "error");
    }
  } finally {
    if (btn) btn.disabled = false;
  }
}

/* ──────────────── connection settings ──────────────── */

function getBase() {
  const stored = (localStorage.getItem("dw_base") || "").trim().replace(/\/+$/, "");
  if (stored) return stored;
  // Fallback: value typed into the field but not yet committed to localStorage
  // (e.g. the user typed it and fired a request before clicking "Save").
  // Фолбэк: значение, набранное в поле, но ещё не сохранённое в localStorage
  // (например, пользователь ввёл ключ и сделал запрос, не нажав «Сохранить»).
  const el = $("dw-base");
  return el ? el.value.trim().replace(/\/+$/, "") : "";
}

function getKey() {
  const stored = (localStorage.getItem("dw_key") || "").trim();
  if (stored) return stored;
  // Fallback: value typed into the field but not yet committed to localStorage.
  // Фолбэк: значение, набранное в поле, но ещё не сохранённое в localStorage.
  const el = $("dw-key");
  return el ? el.value.trim() : "";
}

// Per-tab temp group id, persisted in sessionStorage for pagehide cleanup.
// Ид групповой временной папки на вкладку, хранится в sessionStorage
// для уборки при закрытии вкладки.
function getGroup() {
  let g = sessionStorage.getItem("dw_group");
  if (!g) {
    g = "ui-" + Date.now().toString(36) + "-" + Math.random().toString(36).slice(2, 10);
    sessionStorage.setItem("dw_group", g);
  }
  return g;
}

/* ──────────────── API client ──────────────── */

/**
 * POST JSON to a service endpoint.
 * - 401 → friendly prompt (switch to the Status tab, focus the key field) + AuthError
 * - 503 (with opts.retry503) → up to 5 attempts, 2 s pause between, toasts
 * - non-2xx → Error with the server's JSON error message
 *
 * POST JSON на эндпоинт сервиса.
 * - 401 → понятное сообщение (переключение на вкладку «Статус», фокус на поле ключа) + AuthError
 * - 503 (с opts.retry503) → до 5 попыток, пауза 2 с между ними, toasts
 * - не-2xx → Error с JSON-сообщением об ошибке от сервера
 */
async function api(path, body, opts = {}) {
  const headers = { "Content-Type": "application/json" };
  const key = getKey();
  if (key) headers["X-API-Key"] = key;

  const maxTries = opts.retry503 ? 5 : 1;
  let resp;
  for (let attempt = 1; ; attempt++) {
    resp = await fetch(getBase() + path, {
      method: "POST",
      headers,
      body: JSON.stringify(body),
    }).catch((e) => {
      throw new Error(t("err_no_response", { detail: e.message }));
    });

    if (resp.status === 401) {
      onAuthError(await errorText(resp));
      throw new AuthError("401");
    }
    if (resp.status === 503 && attempt < maxTries) {
      toast(t("toast_503", { n: attempt }), "warn");
      await sleep(2000);
      continue;
    }
    break;
  }

  if (!resp.ok) {
    throw new Error(await errorText(resp));
  }
  return resp;
}

/* ──── temp uploads (PDF + images) ──── */

const uploaded = new Map(); // File → temp name (per page load)
const sessionFiles = []; // temp names uploaded by this tab

function trackFile(name) {
  if (!sessionFiles.includes(name)) sessionFiles.push(name);
  renderFiles();
}

function dropFile(name) {
  const i = sessionFiles.indexOf(name);
  if (i >= 0) sessionFiles.splice(i, 1);
  renderFiles();
}

async function uploadToTemp(file) {
  const cached = uploaded.get(file);
  if (cached) return cached;
  const b64 = await fileToB64(file);
  const resp = await api("/temp/upload", { data: b64, temp_id: getGroup() });
  const j = await resp.json();
  trackFile(j.name);
  uploaded.set(file, j.name);
  return j.name;
}

/* ──────────────── Статус / Status ──────────────── */

function saveSettings() {
  localStorage.setItem("dw_base", $("dw-base").value.trim());
  localStorage.setItem("dw_key", $("dw-key").value.trim());
}

function bindStatus() {
  $("dw-base").value = getBase();
  $("dw-key").value = getKey();

  // Save as you type: committing on `input` guarantees the very next request
  // already carries the key, so "typed it but forgot to click Save" → 401 is
  // gone (the explicit Save button below still works for confirmation).
  // Сохраняем по мере ввода: запись при `input` гарантирует, что следующий
  // запрос уже несёт ключ; ловушка «написал, но забыл нажать Сохранить» → 401
  // исчезает (явная кнопка «Сохранить» ниже по-прежнему работает).
  for (const id of ["dw-base", "dw-key"]) {
    $(id).addEventListener("input", saveSettings);
  }

  $("status-save").addEventListener("click", () => {
    saveSettings();
    toast(t("toast_saved"), "ok");
  });

  $("status-check").addEventListener("click", () => run($("status-check"), async () => {
    const headers = {};
    const key = getKey();
    if (key) headers["X-API-Key"] = key;
    let resp;
    try {
      resp = await fetch(getBase() + "/health", { headers });
    } catch (e) {
      throw new Error(t("err_no_response", { detail: e.message }));
    }
    if (resp.status === 401) {
      onAuthError(await errorText(resp));
      throw new AuthError("401");
    }
    if (!resp.ok) {
      throw new Error(t("err_http", { status: resp.status }));
    }
    const j = await resp.json();
    const out = $("status-out");
    out.innerHTML = "";
    const pre = document.createElement("pre");
    pre.className = "json";
    pre.textContent = JSON.stringify(j, null, 2);
    out.append(pre);
    out.hidden = false;
    toast(t("toast_ok_service"), "ok");
  }));
}

/* ──────────────── PDF ──────────────── */

function bindPdf() {
  $("pdf-file").addEventListener("change", () => {
    fileinfoLabel($("pdf-fileinfo"), $("pdf-file").files[0] || null);
  });

  $("pdf-info").addEventListener("click", () => run($("pdf-info"), async () => {
    const file = $("pdf-file").files[0];
    if (!file) throw new Error(t("err_no_pdf"));
    const name = await uploadToTemp(file);
    const resp = await api("/pdf/info", { file: name });
    const j = await resp.json();

    const out = $("pdf-info-out");
    out.innerHTML = "";
    const dl = document.createElement("dl");
    const row = (k, v) => {
      const dt = document.createElement("dt");
      dt.textContent = k;
      const dd = document.createElement("dd");
      dd.textContent = String(v);
      dl.append(dt, dd);
    };
    row(t("info_pages"), j.pages);
    row(t("info_pdf_version"), j.pdf_version);
    row(t("info_page_size"), (j.width || 0).toFixed(1) + " × " + (j.height || 0).toFixed(1));
    row(t("info_orientation"), j.orientation);
    row(t("info_paper"), j.paper_size);
    row(t("info_filesize"), (j.file_size / 1024).toFixed(1) + " " + t("kib"));
    const meta = j.metadata;
    if (meta && typeof meta === "object") {
      for (const [k, v] of Object.entries(meta)) {
        if (v === null || v === undefined || v === "") continue;
        row(k, v);
      }
    }
    out.append(dl);
    out.hidden = false;
  }));

  $("pdf-render").addEventListener("click", () => run($("pdf-render"), async () => {
    const file = $("pdf-file").files[0];
    if (!file) throw new Error(t("err_no_pdf"));
    const name = await uploadToTemp(file);
    const body = { file: name, npage: optNum($("pdf-npage")) || 1, format: $("pdf-format").value };
    const w = optNum($("pdf-width"));
    if (w) body.width = w;
    const h = optNum($("pdf-height"));
    if (h) body.height = h;
    const resp = await api("/pdf/to-image", body);
    const bytes = new Uint8Array(await resp.arrayBuffer());
    const mime = (resp.headers.get("content-type") || "image/jpeg").split(";")[0];
    imagePreview($("pdf-page-out"), bytes, mime, "page-" + body.npage + "." + extOfMime(mime));
  }));

  $("pdf-pages").addEventListener("click", () => run($("pdf-pages"), async () => {
    const file = $("pdf-file").files[0];
    if (!file) throw new Error(t("err_no_pdf"));
    const name = await uploadToTemp(file);
    const body = { file: name, format: $("pdf-pages-format").value };
    const w = optNum($("pdf-pages-width"));
    if (w) body.width = w;
    const h = optNum($("pdf-pages-height"));
    if (h) body.height = h;
    body.keep_ratio = $("pdf-pages-keepratio").checked;
    const resp = await api("/pdf/to-images", body);
    const items = await resp.json();
    const out = $("pdf-pages-out");
    out.innerHTML = "";
    for (const it of items) {
      const bytes = b64ToBytes(it.data);
      const url = URL.createObjectURL(new Blob([bytes], { type: it.mime }));
      const cell = document.createElement("div");
      cell.className = "grid-cell";
      const img = document.createElement("img");
      img.src = url;
      const cap = document.createElement("div");
      cap.className = "grid-cap";
      cap.textContent = t("page_cap", { page: it.page, w: it.width, h: it.height });
      const a = document.createElement("a");
      a.className = "btn small";
      a.href = url;
      a.download = "page-" + it.page + "." + extOfMime(it.mime);
      a.textContent = t("btn_download");
      cell.append(img, cap, a);
      out.append(cell);
    }
    out.hidden = false;
  }));
}

/* ──────────────── Изображения / Images ──────────────── */

function bindImages() {
  $("img-file").addEventListener("change", () => {
    fileinfoLabel($("img-fileinfo"), $("img-file").files[0] || null);
  });

  $("img-resize").addEventListener("click", () => run($("img-resize"), async () => {
    const file = $("img-file").files[0];
    if (!file) throw new Error(t("err_no_image"));
    const w = optNum($("img-width"));
    const h = optNum($("img-height"));
    if (!w && !h) throw new Error(t("err_wh"));
    const name = await uploadToTemp(file);
    const body = { file: name };
    if (w) body.width = w;
    if (h) body.height = h;
    const fmt = $("img-format").value;
    if (fmt) body.format = fmt;
    const q = optNum($("img-quality"));
    if (q) body.quality = Math.min(100, Math.max(1, q));
    body.keep_ratio = $("img-keepratio").checked;
    const resp = await api("/image/resize", body);
    const bytes = new Uint8Array(await resp.arrayBuffer());
    const mime = (resp.headers.get("content-type") || "image/jpeg").split(";")[0];
    imagePreview($("img-resize-out"), bytes, mime, "resized." + extOfMime(mime));
  }));

  // ── images → PDF (order = chips) ──
  // ── изображения → PDF (порядок = чипы) ──
  const list = [];

  const renderChips = () => {
    const ul = $("imgpdf-list");
    ul.innerHTML = "";
    list.forEach((f, i) => {
      const li = document.createElement("li");
      li.className = "chip";
      const label = document.createElement("span");
      label.textContent = (i + 1) + ". " + f.name;
      li.append(label);
      const mk = (text, title, fn) => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "chip-btn";
        b.textContent = text;
        b.title = title;
        b.addEventListener("click", fn);
        return b;
      };
      li.append(mk("↑", t("chip_up"), () => {
        if (i > 0) { [list[i - 1], list[i]] = [list[i], list[i - 1]]; renderChips(); }
      }));
      li.append(mk("↓", t("chip_down"), () => {
        if (i < list.length - 1) { [list[i + 1], list[i]] = [list[i], list[i + 1]]; renderChips(); }
      }));
      li.append(mk("✕", t("chip_remove"), () => { list.splice(i, 1); renderChips(); }));
      ul.append(li);
    });
  };

  $("imgpdf-files").addEventListener("change", () => {
    for (const f of $("imgpdf-files").files) list.push(f);
    $("imgpdf-files").value = "";
    renderChips();
  });

  $("imgpdf").addEventListener("click", () => run($("imgpdf"), async () => {
    if (list.length === 0) throw new Error(t("err_no_img"));
    const names = [];
    for (const f of list) names.push(await uploadToTemp(f));
    const body = { files: names.join(","), pagesize: $("imgpdf-pagesize").value };
    const m = optNumZero($("imgpdf-margin"));
    if (m !== null) body.margin = m;
    const resp = await api("/images/to-pdf", body);
    const bytes = new Uint8Array(await resp.arrayBuffer());
    pdfPreview($("imgpdf-out"), bytes, "images.pdf");
  }));
}

/* ──────────────── Текст / Text ──────────────── */

function bindText() {
  $("md-btn").addEventListener("click", () => run($("md-btn"), async () => {
    const text = $("md-text").value;
    if (!text.trim()) throw new Error(t("err_no_md"));
    const body = { text, pagesize: $("md-pagesize").value };
    const m = optNumZero($("md-margin"));
    if (m !== null) body.margin = m;
    const resp = await api("/markdown/to-pdf", body);
    const bytes = new Uint8Array(await resp.arrayBuffer());
    pdfPreview($("md-out"), bytes, "markdown.pdf");
  }));

  let docxText = null; // { text, kind: "txt" | "md" }

  $("docx-file").addEventListener("change", () => {
    fileinfoLabel($("docx-fileinfo"), $("docx-file").files[0] || null);
    docxText = null;
    $("docx-out").hidden = true;
    $("docx-download").hidden = true;
  });

  const doDocx = (kind) => run(kind === "txt" ? $("docx-text") : $("docx-md"), async () => {
    const file = $("docx-file").files[0];
    if (!file) throw new Error(t("err_no_docx"));
    const b64 = await fileToB64(file);
    const resp = await api(kind === "txt" ? "/docx/to-text" : "/docx/to-markdown", { data: b64 });
    const text = await resp.text();
    docxText = { text, kind };
    const out = $("docx-out");
    out.value = text;
    out.hidden = false;
    const dl = $("docx-download");
    const baseName = (file.name.replace(/\.docx$/i, "") || "document");
    dl.download = baseName + (kind === "txt" ? ".txt" : ".md");
    dl.href = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
    dl.hidden = false;
  });

  $("docx-text").addEventListener("click", () => doDocx("txt"));
  $("docx-md").addEventListener("click", () => doDocx("md"));

  $("docx-copy").addEventListener("click", () => {
    if (!docxText) { toast(t("err_convert_first"), "warn"); return; }
    navigator.clipboard.writeText(docxText.text).then(
      () => toast(t("toast_copied"), "ok"),
      () => toast(t("err_clipboard"), "error"),
    );
  });
}

/* ──────────────── OCR ──────────────── */

function bindOcr() {
  $("ocr-file").addEventListener("change", () => {
    fileinfoLabel($("ocr-fileinfo"), $("ocr-file").files[0] || null);
  });

  $("ocr-btn").addEventListener("click", () => run($("ocr-btn"), async () => {
    const file = $("ocr-file").files[0];
    if (!file) throw new Error(t("err_no_ocrfile"));
    const name = await uploadToTemp(file);
    const body = { file: name };
    const pages = $("ocr-pages").value.trim();
    if (pages) body.pages = pages;

    const prog = $("ocr-progress");
    prog.hidden = false;
    prog.textContent = t("ocr_progress");
    try {
      const resp = await api("/ocr", body, { retry503: true });
      const j = await resp.json();
      const hasText = !!(j.text && j.text.length);
      const out = $("ocr-out");
      out.value = j.text || "";
      out.hidden = !hasText;
      $("ocr-download").hidden = !hasText;
      if (hasText) {
        const baseName = file.name.replace(/\.[^.]+$/, "") || "ocr";
        $("ocr-download").download = baseName + ".txt";
        $("ocr-download").href = URL.createObjectURL(new Blob([j.text], { type: "text/plain;charset=utf-8" }));
      }
      toast(t("toast_ocr_done", { n: j.pages || 1 }), "ok");
    } finally {
      prog.hidden = true;
    }
  }));

  $("ocr-copy").addEventListener("click", () => {
    const out = $("ocr-out");
    if (out.hidden || !out.value) { toast(t("err_no_ocrtext"), "warn"); return; }
    navigator.clipboard.writeText(out.value).then(
      () => toast(t("toast_copied"), "ok"),
      () => toast(t("err_clipboard"), "error"),
    );
  });
}

/* ──────────────── Barcodes ──────────────── */

let bcResult = null; // last decoded symbols (for copy/download)

function bboxStr(b) {
  return b.bbox ? b.bbox.x + "," + b.bbox.y + " " + b.bbox.w + "×" + b.bbox.h : "—";
}

function bcText(items) {
  const head = t("th_page") + "\t" + t("th_type") + "\t" + t("th_value") + "\t" + t("th_bbox");
  const rows = items.map((b) => [b.page, b.type, b.value, b.bbox ? bboxStr(b).replace("—", "") : ""].join("\t"));
  return [head].concat(rows).join("\n");
}

function bindBarcode() {
  $("bc-file").addEventListener("change", () => {
    fileinfoLabel($("bc-fileinfo"), $("bc-file").files[0] || null);
  });

  $("bc-btn").addEventListener("click", () => run($("bc-btn"), async () => {
    const file = $("bc-file").files[0];
    if (!file) throw new Error(t("err_no_ocrfile"));
    const name = await uploadToTemp(file);
    const body = { file: name };
    const pages = $("bc-pages").value.trim();
    if (pages) body.pages = pages;
    const formats = $("bc-formats").value.trim();
    if (formats) body.formats = formats;

    const resp = await api("/barcode/read", body);
    const j = await resp.json();
    const items = j.barcodes || [];
    bcResult = items;

    const bodyEl = $("bc-body");
    bodyEl.innerHTML = "";
    for (const b of items) {
      const tr = document.createElement("tr");
      const tdP = document.createElement("td"); tdP.textContent = b.page;
      const tdT = document.createElement("td"); tdT.textContent = b.type;
      const tdV = document.createElement("td"); tdV.textContent = b.value;
      const tdB = document.createElement("td"); tdB.textContent = bboxStr(b);
      tr.append(tdP, tdT, tdV, tdB);
      bodyEl.append(tr);
    }
    $("bc-table").hidden = items.length === 0;
    $("bc-empty").hidden = items.length > 0;

    const baseName = file.name.replace(/\.[^.]+$/, "") || "barcodes";
    $("bc-download").download = baseName + ".txt";
    $("bc-download").href = URL.createObjectURL(new Blob([bcText(items)], { type: "text/plain;charset=utf-8" }));
    $("bc-download").hidden = items.length === 0;

    toast(t("toast_bc_done", { n: items.length }), items.length ? "ok" : "warn");
  }));

  $("bc-copy").addEventListener("click", () => {
    if (!bcResult || !bcResult.length) { toast(t("bc_noresult"), "warn"); return; }
    navigator.clipboard.writeText(bcText(bcResult)).then(
      () => toast(t("toast_copied"), "ok"),
      () => toast(t("err_clipboard"), "error"),
    );
  });
}

/* ──────────────── Файлы / Files ──────────────── */

function renderFiles() {
  const badge = $("files-badge");
  badge.hidden = sessionFiles.length === 0;
  badge.textContent = sessionFiles.length;

  $("files-empty").hidden = sessionFiles.length > 0;
  $("files-table").hidden = sessionFiles.length === 0;
  $("files-group").textContent = getGroup();

  const body = $("files-body");
  body.innerHTML = "";
  for (const name of sessionFiles) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.textContent = name;
    const act = document.createElement("td");

    const dl = document.createElement("button");
    dl.type = "button";
    dl.className = "btn small";
    dl.textContent = t("btn_download");
    dl.addEventListener("click", () => run(dl, async () => {
      const resp = await api("/temp/download", { name });
      const blob = await resp.blob();
      downloadBlob(blob, name.split("/").pop() || "file");
    }));

    const del = document.createElement("button");
    del.type = "button";
    del.className = "btn small danger";
    del.textContent = t("btn_delete");
    del.addEventListener("click", () => run(del, async () => {
      await api("/temp/delete", { name });
      dropFile(name);
    }));

    act.append(dl, del);
    tr.append(td, act);
    body.append(tr);
  }
}

function bindFiles() {
  $("files-clean").addEventListener("click", () => run($("files-clean"), async () => {
    const group = getGroup();
    await api("/temp/clean", { temp_id: group });
    sessionFiles.length = 0;
    uploaded.clear();
    sessionStorage.removeItem("dw_group");
    renderFiles();
    toast(t("toast_group_cleaned"), "ok");
  }));
}

/* ──── best-effort group cleanup on tab close ──── */
/* ──── best-effort уборка группы при закрытии вкладки ──── */

window.addEventListener("pagehide", () => {
  const group = sessionStorage.getItem("dw_group");
  if (!group) return;
  sessionStorage.removeItem("dw_group");
  const headers = { "Content-Type": "application/json" };
  const key = getKey();
  if (key) headers["X-API-Key"] = key;
  try {
    fetch(getBase() + "/temp/clean", {
      method: "POST",
      headers,
      body: JSON.stringify({ temp_id: group }),
      keepalive: true,
    }).catch(() => {});
  } catch { /* best effort */ }
});

/* ──────────────── init ──────────────── */

document.addEventListener("DOMContentLoaded", () => {
  applyI18n();
  bindTabs();
  bindStatus();
  bindPdf();
  bindImages();
  bindText();
  bindOcr();
  bindBarcode();
  bindFiles();
  renderFiles();
});
