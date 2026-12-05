use std::collections::BTreeMap;

use image::{ImageBuffer, Rgba};
use pdfium_render::prelude::*;

use crate::error::ApiError;

/// True when the buffer carries a PDF magic header (`%PDF`) near its start,
/// as the PDF specification permits (the header may be preceded by a short
/// preamble of arbitrary bytes).
///
/// Настоящий PDF несёт магический заголовок `%PDF` ближе к началу файла
/// (спецификация допускает короткий произвольный пролог перед ним).
fn looks_like_pdf(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    head.windows(4).any(|w| w == b"%PDF")
}

/// Open a PDF document from a byte slice. Errors map to HTTP 400 (invalid PDF).
///
/// A file that carries a valid `%PDF` header but still cannot be opened by
/// pdfium is reported as **corrupted**; anything else is reported as a generic
/// open failure.
///
/// Открытие PDF-документа из байтового среза. Ошибки маппятся в HTTP 400
/// (неверный PDF). Файл с корректным заголовком `%PDF`, который тем не менее
/// не удаётся открыть, сообщается как **повреждённый**; всё остальное — как
/// общая ошибка открытия.
pub fn load_document<'a>(
    pdfium: &'a Pdfium,
    bytes: &'a [u8],
) -> Result<PdfDocument<'a>, ApiError> {
    pdfium.load_pdf_from_byte_slice(bytes, None).map_err(|e| {
        if looks_like_pdf(bytes) {
            ApiError::bad_request("файл повреждён / file is corrupted")
        } else {
            ApiError::bad_request(format!(
                "не удалось открыть PDF: {e} / failed to open PDF: {e}"
            ))
        }
    })
}

/// Number of pages in the document.
///
/// Количество страниц в документе.
pub fn page_count(doc: &PdfDocument<'_>) -> usize {
    doc.pages().len() as usize
}

/// Human-readable label of the PDF document version.
///
/// Человекочитаемая метка версии PDF-документа.
pub fn version_label(v: PdfDocumentVersion) -> String {
    match v {
        PdfDocumentVersion::Unset => "unknown".to_string(),
        PdfDocumentVersion::Pdf1_0 => "1.0".to_string(),
        PdfDocumentVersion::Pdf1_1 => "1.1".to_string(),
        PdfDocumentVersion::Pdf1_2 => "1.2".to_string(),
        PdfDocumentVersion::Pdf1_3 => "1.3".to_string(),
        PdfDocumentVersion::Pdf1_4 => "1.4".to_string(),
        PdfDocumentVersion::Pdf1_5 => "1.5".to_string(),
        PdfDocumentVersion::Pdf1_6 => "1.6".to_string(),
        PdfDocumentVersion::Pdf1_7 => "1.7".to_string(),
        PdfDocumentVersion::Pdf2_0 => "2.0".to_string(),
        // `Other(n)` carries a two-digit "raw" number (21 means 2.1, 34 means 3.4).
        // `Other(n)` несёт двузначное «сырое» число (21 — это 2.1, 34 — это 3.4).
        PdfDocumentVersion::Other(n) => format!("{}.{}", n / 10, n % 10),
    }
}

/// Label of the first page's orientation.
///
/// Метка ориентации первой страницы.
pub fn orientation_label(o: PdfPageOrientation) -> &'static str {
    match o {
        PdfPageOrientation::Portrait => "portrait",
        PdfPageOrientation::Landscape => "landscape",
    }
}

/// Paper size recognised for a page size given in PDF points.
///
/// Points are converted to millimetres and rounded before matching against
/// standard sizes (A3/A4/A5 portrait and landscape, US Letter). Everything
/// else is reported as a custom size in millimetres.
///
/// Распознанный размер бумаги для размеров страницы, данных в PDF-точках.
///
/// Точки переводятся в миллиметры и округляются перед сопоставлением со
/// стандартными размерами (A3/A4/A5 книжная и альбомная, US Letter). Всё
/// остальное отчитывается как кастомный размер в миллиметрах.
pub fn paper_size_label(width_pt: f32, height_pt: f32) -> String {
    let w = (width_pt * 25.4 / 72.0).round() as u32;
    let h = (height_pt * 25.4 / 72.0).round() as u32;
    match (w, h) {
        (210, 297) => "A4".to_string(),
        (297, 210) => "A4 landscape".to_string(),
        (216, 279) => "US Letter".to_string(),
        (279, 216) => "US Letter landscape".to_string(),
        (148, 210) => "A5".to_string(),
        (210, 148) => "A5 landscape".to_string(),
        (297, 420) => "A3".to_string(),
        (420, 297) => "A3 landscape".to_string(),
        _ => format!("custom {w}\u{00d7}{h} mm"),
    }
}

/// Document metadata as a flat string map (empty if the PDF has no Info dictionary).
///
/// Метаданные документа как плоская карта строк (пустая, если в PDF нет Info-словаря).
pub fn metadata_map(doc: &PdfDocument<'_>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for tag in doc.metadata().iter() {
        map.insert(format!("{:?}", tag.tag_type()), tag.value().to_string());
    }
    map
}

/// Render one PDF page to an RGBA image at the given scale.
///
/// `page_no` is 0-based. The caller may rescale the result if a specific
/// target size is needed.
///
/// Рендер одной страницы PDF в RGBA-изображение с данным масштабом.
///
/// `page_no` — 0-based. Вызовщик может переисходовать результат, если нужен
/// конкретный целевой размер.
pub fn render_page_to_image(
    doc: &PdfDocument<'_>,
    page_no: usize,
    scale: f32,
) -> Result<ImageBuffer<Rgba<u8>, Vec<u8>>, ApiError> {
    let page = doc.pages().get(page_no as i32).map_err(|_| {
        ApiError::bad_request(format!(
            "страница {} не найдена (в документе {} стр.) / page {} not found (document has {} pages)",
            page_no + 1,
            page_count(doc),
            page_no + 1,
            page_count(doc)
        ))
    })?;

    let w = (page.width().value * scale).round().max(1.0) as u32;
    let h = (page.height().value * scale).round().max(1.0) as u32;

    // Rendering an in-memory bitmap can only fail for an invalid page, which is
    // impossible here (the page comes from a successfully opened document and the
    // target size is limited to >= 1).
    // Рендер в bitmap в памяти падает только для невалидной страницы, что здесь
    // невозможно (страница взята из успешно открытого документа, а целевой
    // размер ограничен >= 1).
    let bitmap = page
        .render(w as i32, h as i32, None)
        .expect("rendering a valid PDF page to an in-memory bitmap cannot fail");

    let width = bitmap.width() as u32;
    let height = bitmap.height() as u32;
    let bytes: Vec<u8> = bitmap.as_rgba_bytes().to_vec();
    // `as_rgba_bytes` always returns exactly `width * height * 4` bytes.
    // `as_rgba_bytes` всегда возвращает ровно `width * height * 4` байта.
    Ok(ImageBuffer::from_raw(width, height, bytes).expect("RGBA byte length always matches the bitmap dimensions"))
}

/// Render a list of pages (0-based, already bounded) into RGBA images.
/// Used by the OCR path for PDF input.
///
/// Рендер списка страниц (0-based, уже ограниченного) в RGBA-изображения.
/// Используется в OCR-потоке для PDF-входа.
pub fn pdf_to_images(
    doc: &PdfDocument<'_>,
    pages: &[usize],
    scale: f32,
) -> Result<Vec<ImageBuffer<Rgba<u8>, Vec<u8>>>, ApiError> {
    let mut out = Vec::with_capacity(pages.len());
    for p in pages {
        out.push(render_page_to_image(doc, *p, scale)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    fn pdfium() -> Pdfium {
        // Route through the shared lookup so the process-global pdfium bindings are
        // always established on the same code path.
        // Маршрутизация через общий lookup, чтобы process-глобальные pdfium-биндинги
        // устанавливались всегда по одному и тому же кодовому пути.
        crate::make_pdfium_in(vec![std::path::PathBuf::from("pdfium/bin/pdfium.dll")])
    }

    fn fixture_pdf() -> Vec<u8> {
        std::fs::read("tests/fixtures/sample_invoice.pdf").unwrap()
    }

    #[test]
    fn load_corrupt_pdf_reports_corrupted() {
        // `broken_scan.pdf` carries a valid `%PDF` header but fails to parse:
        // it must be reported as "corrupted", not with a generic open error.
        let p = pdfium();
        let bytes = std::fs::read("tests/fixtures/broken_scan.pdf").unwrap();
        assert!(looks_like_pdf(&bytes), "fixture must carry a %PDF header");
        let e = load_document(&p, &bytes).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.message.contains("повреждён"), "got: {}", e.message);
        assert!(e.message.contains("file is corrupted"), "got: {}", e.message);
    }

    #[test]
    fn load_non_pdf_stays_generic_open_error() {
        // `bad.pdf` has no `%PDF` header at all: it must keep the generic
        // "failed to open PDF" message (not the "corrupted" one).
        let p = pdfium();
        let bytes = std::fs::read("tests/fixtures/bad.pdf").unwrap();
        assert!(!looks_like_pdf(&bytes), "fixture must NOT carry a %PDF header");
        let e = load_document(&p, &bytes).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.message.contains("failed to open PDF"), "got: {}", e.message);
        assert!(!e.message.contains("file is corrupted"), "got: {}", e.message);
    }

    #[test]
    fn looks_like_pdf_detects_header_with_preamble() {
        assert!(looks_like_pdf(b"%PDF-1.4\n..."));
        assert!(looks_like_pdf(b"\r\n\0garbage%PDF-1.7"));
        assert!(!looks_like_pdf(b"plain text, no header"));
        assert!(!looks_like_pdf(b""));
        // A header beyond the 1024-byte preamble window is not detected.
        let mut far = vec![b'x'; 1030];
        far.extend_from_slice(b"%PDF");
        assert!(!looks_like_pdf(&far));
    }

    #[test]
    fn render_page_to_image_produces_expected_dimensions() {
        let p = pdfium();
        let bytes = fixture_pdf();
        let doc = load_document(&p, &bytes).unwrap();
        let img = render_page_to_image(&doc, 0, 2.0).unwrap();
        assert!(img.width() > 100 && img.height() > 100);
    }

    #[test]
    fn render_missing_page_is_bad_request() {
        let p = pdfium();
        let bytes = fixture_pdf();
        let doc = load_document(&p, &bytes).unwrap();
        let e = render_page_to_image(&doc, 99, 1.0).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn load_invalid_pdf_is_bad_request() {
        let p = pdfium();
        let e = load_document(&p, b"not a pdf").unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn page_count_matches_document() {
        let p = pdfium();
        let bytes = fixture_pdf();
        let doc = load_document(&p, &bytes).unwrap();
        assert!(page_count(&doc) >= 1);
    }

    #[test]
    fn pdf_to_images_renders_all_requested_pages() {
        let p = pdfium();
        let bytes = fixture_pdf();
        let doc = load_document(&p, &bytes).unwrap();
        let imgs = pdf_to_images(&doc, &[0], 1.0).unwrap();
        assert_eq!(imgs.len(), 1);
        assert!(imgs[0].width() > 50);
    }

    #[test]
    fn pdf_to_images_propagates_render_errors() {
        let p = pdfium();
        let bytes = fixture_pdf();
        let doc = load_document(&p, &bytes).unwrap();
        let e = pdf_to_images(&doc, &[99], 1.0).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn version_label_covers_all_variants() {
        assert_eq!(version_label(PdfDocumentVersion::Unset), "unknown");
        assert_eq!(version_label(PdfDocumentVersion::Pdf1_0), "1.0");
        assert_eq!(version_label(PdfDocumentVersion::Pdf1_1), "1.1");
        assert_eq!(version_label(PdfDocumentVersion::Pdf1_2), "1.2");
        assert_eq!(version_label(PdfDocumentVersion::Pdf1_3), "1.3");
        assert_eq!(version_label(PdfDocumentVersion::Pdf1_4), "1.4");
        assert_eq!(version_label(PdfDocumentVersion::Pdf1_5), "1.5");
        assert_eq!(version_label(PdfDocumentVersion::Pdf1_6), "1.6");
        assert_eq!(version_label(PdfDocumentVersion::Pdf1_7), "1.7");
        assert_eq!(version_label(PdfDocumentVersion::Pdf2_0), "2.0");
        assert_eq!(version_label(PdfDocumentVersion::Other(21)), "2.1");
        assert_eq!(version_label(PdfDocumentVersion::Other(34)), "3.4");
    }

    #[test]
    fn orientation_label_maps_both_orientations() {
        assert_eq!(orientation_label(PdfPageOrientation::Portrait), "portrait");
        assert_eq!(orientation_label(PdfPageOrientation::Landscape), "landscape");
    }

    #[test]
    fn paper_size_label_recognises_standard_sizes() {
        assert_eq!(paper_size_label(595.0, 842.0), "A4");
        assert_eq!(paper_size_label(842.0, 595.0), "A4 landscape");
        assert_eq!(paper_size_label(612.0, 792.0), "US Letter");
        assert_eq!(paper_size_label(792.0, 612.0), "US Letter landscape");
        assert_eq!(paper_size_label(420.0, 595.0), "A5");
        assert_eq!(paper_size_label(595.0, 420.0), "A5 landscape");
        assert_eq!(paper_size_label(842.0, 1191.0), "A3");
        assert_eq!(paper_size_label(1191.0, 842.0), "A3 landscape");
        assert_eq!(paper_size_label(100.0, 200.0), "custom 35\u{00d7}71 mm");
    }

    #[test]
    fn info_rich_fixture_has_all_metadata_and_a4_size() {
        let p = pdfium();
        let bytes = std::fs::read("tests/fixtures/info_rich.pdf").unwrap();
        let doc = load_document(&p, &bytes).unwrap();
        assert_eq!(page_count(&doc), 1);
        assert_eq!(version_label(doc.version()), "1.7");

        let page = doc.pages().get(0).unwrap();
        assert_eq!(page.width().value, 595.0);
        assert_eq!(page.height().value, 842.0);
        assert_eq!(orientation_label(page.orientation()), "portrait");
        assert_eq!(paper_size_label(page.width().value, page.height().value), "A4");

        let meta = metadata_map(&doc);
        assert_eq!(meta.len(), 8);
        assert_eq!(meta["Title"], "DocWorks Info Fixture");
        assert_eq!(meta["Author"], "Fixture Author");
        assert_eq!(meta["Subject"], "Metadata fixture subject");
        assert_eq!(meta["Keywords"], "pdf, fixture, ocr");
        assert_eq!(meta["Creator"], "Fixture Creator App");
        assert_eq!(meta["Producer"], "Fixture Producer 1.0");
        assert_eq!(meta["CreationDate"], "D:20260101120000Z");
        assert_eq!(meta["ModificationDate"], "D:20260102083000Z");
    }

    #[test]
    fn landscape_fixture_is_a4_landscape() {
        let p = pdfium();
        let bytes = std::fs::read("tests/fixtures/landscape.pdf").unwrap();
        let doc = load_document(&p, &bytes).unwrap();
        let page = doc.pages().get(0).unwrap();
        assert_eq!(page.width().value, 842.0);
        assert_eq!(page.height().value, 595.0);
        assert_eq!(orientation_label(page.orientation()), "landscape");
        assert_eq!(
            paper_size_label(page.width().value, page.height().value),
            "A4 landscape"
        );
        assert!(metadata_map(&doc).is_empty());
    }

    #[test]
    fn custom_size_fixture_reports_custom_millimetres() {
        let p = pdfium();
        let bytes = std::fs::read("tests/fixtures/custom_size.pdf").unwrap();
        let doc = load_document(&p, &bytes).unwrap();
        let page = doc.pages().get(0).unwrap();
        assert_eq!(paper_size_label(page.width().value, page.height().value), "custom 35\u{00d7}71 mm");
    }

    #[test]
    fn empty_pages_fixture_loads_with_zero_pages() {
        let p = pdfium();
        let bytes = std::fs::read("tests/fixtures/empty_pages.pdf").unwrap();
        let doc = load_document(&p, &bytes).unwrap();
        assert_eq!(page_count(&doc), 0);
    }

    #[test]
    fn sample_invoice_exposes_creation_date_and_version() {
        let p = pdfium();
        let bytes = fixture_pdf();
        let doc = load_document(&p, &bytes).unwrap();
        let meta = metadata_map(&doc);
        assert_eq!(meta.len(), 1);
        assert!(meta["CreationDate"].starts_with("D:2026"));
        assert_eq!(version_label(doc.version()), "1.3");
    }
}
