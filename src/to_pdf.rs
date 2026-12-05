use image::{ImageBuffer, Rgba};
use printpdf::{
    Mm, Op, PdfDocument, PdfPage, Pt, RawImage, RawImageData, RawImageFormat, XObjectTransform,
    PdfSaveOptions,
};

use crate::error::ApiError;

/// Page dimensions in millimetres.
///
/// Размеры страниц в миллиметрах.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSize {
    A4,
    Letter,
}

impl PageSize {
    pub fn size_mm(self) -> (f32, f32) {
        match self {
            PageSize::A4 => (210.0, 297.0),
            PageSize::Letter => (215.9, 279.4),
        }
    }
}

impl std::str::FromStr for PageSize {
    type Err = ApiError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "a4" => Ok(PageSize::A4),
            "letter" => Ok(PageSize::Letter),
            other => Err(ApiError::bad_request(format!(
                "неизвестный pagesize '{other}' (используйте a4 или letter) / unknown pagesize '{other}' (use a4 or letter)"
            ))),
        }
    }
}

/// Build a PDF document with one page per image.
///
/// Images are scaled to fill the available width (page width minus the
/// margins on both sides) while preserving aspect ratio; they are laid out
/// top to bottom with a small gap. Margins are in millimetres.
///
/// Построение PDF-документа с одной страницей на изображение.
///
/// Изображения масштабируются, чтобы заполнить доступную ширину (ширина
/// страницы минус поля по обеим сторонам), с сохранением пропорций; они
/// выстраиваются сверху вниз с небольшим зазором. Поле — в миллиметрах.
pub fn images_to_pdf(images: &[ImageBuffer<Rgba<u8>, Vec<u8>>], pagesize: PageSize, margin_mm: f32) -> Result<Vec<u8>, ApiError> {
    let (page_w, page_h) = pagesize.size_mm();
    let page_w_pt = Pt(page_w * 25.4 / 10.0);
    let page_h_pt = Pt(page_h * 25.4 / 10.0);
    let margin_pt = Pt(margin_mm * 25.4 / 10.0);
    let usable_w_pt = page_w_pt - margin_pt * 2.0;
    let usable_h_pt = page_h_pt - margin_pt * 2.0;

    let mut warnings = Vec::new();
    let mut doc = PdfDocument::new("DocWorks");

    for img in images {
        let (w_px, h_px) = img.dimensions();
        let w_px = w_px.max(1);
        let h_px = h_px.max(1);

        // Fit into the available rectangle, preserving aspect ratio.
        // Вписать в доступный прямоугольник, сохраняя пропорции.
        let (fit_w, _fit_h) = if h_px as f32 / w_px as f32 > usable_h_pt.0 / usable_w_pt.0 {
            (usable_h_pt * (w_px as f32 / h_px as f32), usable_h_pt)
        } else {
            (usable_w_pt, usable_w_pt * (h_px as f32 / w_px as f32))
        };

        // Encode the image as raw RGBA8 for printpdf.
        // Кодирование изображения в raw RGBA8 для printpdf.
        let pixels: Vec<u8> = img.as_raw().to_vec();
        let raw = RawImage {
            pixels: RawImageData::U8(pixels),
            width: w_px as usize,
            height: h_px as usize,
            data_format: RawImageFormat::RGBA8,
            tag: Vec::new(),
        };
        let xobj = doc.add_image(&raw);

        // Pick the DPI so printpdf's auto-scale (pt = px * 25.4 / dpi) maps
        // w_px exactly to fit_w.
        // DPI так, чтобы авто-масштаб printpdf (pt = px * 25.4 / dpi) точно маппил w_px → fit_w.
        let dpi = 25.4 * w_px as f32 / fit_w.0;

        let transform = XObjectTransform {
            dpi: Some(dpi),
            translate_x: Some(margin_pt),
            translate_y: Some(margin_pt),
            ..Default::default()
        };

        let mut page_ops = Vec::new();
        page_ops.push(Op::UseXobject {
            id: xobj,
            transform,
        });
        doc.pages.push(PdfPage::new(Mm(page_w), Mm(page_h), page_ops));
    }

    if doc.pages.is_empty() {
        return Err(ApiError::bad_request("нет изображений для размещения в PDF / no images to place into the PDF"));
    }

    let bytes = doc.save(&PdfSaveOptions::default(), &mut warnings);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgba};

    use super::*;

    fn img(w: u32, h: u32) -> ImageBuffer<Rgba<u8>, Vec<u8>> {
        ImageBuffer::from_fn(w, h, |x, _y| Rgba([(x % 255) as u8, 120, 200, 255]))
    }

    #[test]
    fn pagesize_parsing() {
        assert_eq!("a4".parse::<PageSize>().unwrap(), PageSize::A4);
        assert_eq!("LETTER".parse::<PageSize>().unwrap(), PageSize::Letter);
        assert_eq!("A4".parse::<PageSize>().unwrap(), PageSize::A4);
        let e = "a3".parse::<PageSize>().unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn pagesize_sizes() {
        let (w, h) = PageSize::A4.size_mm();
        assert!((w - 210.0).abs() < f32::EPSILON);
        assert!((h - 297.0).abs() < f32::EPSILON);
        let (w, h) = PageSize::Letter.size_mm();
        assert!((w - 215.9).abs() < 0.01);
        assert!((h - 279.4).abs() < 0.01);
    }

    #[test]
    fn images_to_pdf_produces_valid_pdf() {
        let out = images_to_pdf(&[img(200, 100), img(100, 300)], PageSize::A4, 10.0).unwrap();
        let head = String::from_utf8_lossy(&out[..8.min(out.len())]);
        assert!(head.starts_with("%PDF"), "got: {head}");
        assert!(out.len() > 1000);
    }

    #[test]
    fn images_to_pdf_rejects_empty_list() {
        let e = images_to_pdf(&[], PageSize::A4, 10.0).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn images_to_pdf_accepts_extreme_aspect_ratios() {
        let out = images_to_pdf(&[img(10, 500), img(500, 10)], PageSize::Letter, 0.0).unwrap();
        assert!(out.starts_with(b"%PDF"));
    }
}
