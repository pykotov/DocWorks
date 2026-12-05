use std::io::Cursor;

use image::{ExtendedColorType, ImageBuffer, ImageEncoder, Rgba};

use crate::error::ApiError;
use crate::files::FileKind;

/// Mapping from the API file kind to the `image` crate format.
///
/// Маппинг API-вида на формат crate `image`.
pub fn image_format(kind: FileKind) -> Result<image::ImageFormat, ApiError> {
    match kind {
        FileKind::Jpg => Ok(image::ImageFormat::Jpeg),
        FileKind::Png => Ok(image::ImageFormat::Png),
        FileKind::Bmp => Ok(image::ImageFormat::Bmp),
        other => Err(ApiError::unsupported_media(format!(
            "неподдерживаемый растровый формат {:?} (используйте jpg, png или bmp) / unsupported raster format {:?} (use jpg, png or bmp)",
            other, other
        ))),
    }
}

/// Decode arbitrary raster bytes (png/jpg/bmp) into an RGBA buffer.
///
/// Декодирование произвольных растровых байтов (png/jpg/bmp) в RGBA-буфер.
pub fn decode(bytes: &[u8], kind: FileKind) -> Result<ImageBuffer<Rgba<u8>, Vec<u8>>, ApiError> {
    let format = image_format(kind)?;
    let dynamic = image::ImageReader::with_format(Cursor::new(bytes), format)
        .decode()
        .map_err(|e| ApiError::bad_request(format!("не удалось декодировать изображение: {e} / failed to decode image: {e}")))?;
    Ok(dynamic.into_rgba8())
}

/// Rescale with a high-quality filter.
///
/// Масштабирование с высококачественной фильтрацией.
pub fn resize(img: &ImageBuffer<Rgba<u8>, Vec<u8>>, target_w: u32, target_h: u32) -> ImageBuffer<Rgba<u8>, Vec<u8>> {
    image::imageops::resize(img, target_w, target_h, image::imageops::FilterType::Lanczos3)
}

/// Compute the target size.
///
/// A `None` dimension means "derive it from the other one". If both are
/// `None`, the original size is returned unchanged.
///
/// If **both** dimensions are given, `keep_ratio` selects the fit mode:
/// * `false` — exact `width x height` (aspect ratio is not preserved);
/// * `true` — "contain": the image is scaled inside the `width x height` box,
///   preserving its own aspect ratio.
///
/// Расчёт целевого размера.
///
/// Значения `None` означают «вывести из другого измерения». Если оба `None`,
/// возвращается исходный размер без изменений.
///
/// Если заданы **оба** размера, `keep_ratio` выбирает режим вписывания:
/// * `false` — точный `width x height` (пропорции не сохраняются);
/// * `true` — «вписать»: изображение масштабируется внутрь рамки `width x height`,
///   сохраняя свои пропорции.
pub fn target_size(
    orig_w: u32,
    orig_h: u32,
    width: Option<u32>,
    height: Option<u32>,
    keep_ratio: bool,
) -> (u32, u32) {
    match (width, height) {
        (Some(w), Some(h)) if !keep_ratio => (w.max(1), h.max(1)),
        (Some(w), Some(h)) => {
            // "Contain": scale so the image fits the box, aspect ratio preserved.
            // «Вписать»: масштаб так, чтобы изображение влезло в рамку, пропорции сохранены.
            let scale = (w as f64 / orig_w.max(1) as f64).min(h as f64 / orig_h.max(1) as f64);
            let tw = (orig_w as f64 * scale).round().max(1.0) as u32;
            let th = (orig_h as f64 * scale).round().max(1.0) as u32;
            (tw.min(w.max(1)), th.min(h.max(1)))
        }
        (Some(w), None) => (
            w.max(1),
            ((orig_h as f64 * w as f64) / orig_w.max(1) as f64).round().max(1.0) as u32,
        ),
        (None, Some(h)) => (
            ((orig_w as f64 * h as f64) / orig_h.max(1) as f64).round().max(1.0) as u32,
            h.max(1),
        ),
        (None, None) => (orig_w, orig_h),
    }
}

/// Encode an RGBA image into the required container format.
///
/// `quality` (1-100) only matters for JPEG; PNG is lossless and BMP is
/// uncompressed, so the parameter is ignored for them.
///
/// Кодирование RGBA-изображения в требуемый контейнерный формат.
///
/// `quality` (1-100) имеет смысл только для JPEG; PNG без потерь, а BMP не сжимается,
/// поэтому для них параметр игнорируется.
pub fn encode(img: &ImageBuffer<Rgba<u8>, Vec<u8>>, format: FileKind, quality: Option<u8>) -> Result<Vec<u8>, ApiError> {
    let (w, h) = img.dimensions();
    match format {
        FileKind::Jpg => {
            // JPEG does not store alpha: convert to RGB first.
            // JPEG не хранит альфу: сначала конвертируем в RGB.
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            let mut out: Vec<u8> = Vec::new();
            let enc = match quality {
                Some(q) => image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q.max(1)),
                None => image::codecs::jpeg::JpegEncoder::new(&mut out),
            };
            enc.write_image(rgb.as_raw(), w, h, ExtendedColorType::Rgb8)
                .expect("encoding JPEG into an in-memory buffer cannot fail");
            Ok(out)
        }
        FileKind::Png => {
            let mut out: Vec<u8> = Vec::new();
            image::codecs::png::PngEncoder::new(&mut out)
                .write_image(img.as_raw(), w, h, ExtendedColorType::Rgba8)
                .expect("encoding PNG into an in-memory buffer cannot fail");
            Ok(out)
        }
        FileKind::Bmp => {
            let mut out: Vec<u8> = Vec::new();
            image::codecs::bmp::BmpEncoder::new(&mut out)
                .write_image(img.as_raw(), w, h, ExtendedColorType::Rgba8)
                .expect("encoding BMP into an in-memory buffer cannot fail");
            Ok(out)
        }
        other => Err(ApiError::unsupported_media(format!(
            "неподдерживаемый растровый формат {:?} (используйте jpg, png или bmp) / unsupported raster format {:?} (use jpg, png or bmp)",
            other, other
        ))),
    }
}

/// Full pipeline: decode → (optional resize) → encode.
///
/// `keep_ratio` takes effect when both `width` and `height` are given: `true`
/// fits the image into the box preserving its aspect ratio, `false` forces the
/// exact `width x height`.
///
/// Полный конвейер: decode → (опционально resize) → encode.
///
/// `keep_ratio` действует, когда заданы и `width`, и `height`: `true` вписывает
/// изображение в рамку с сохранением пропорций, `false` принудительно задаёт точный
/// `width x height`.
pub fn transform(
    bytes: &[u8],
    input_kind: FileKind,
    out_format: FileKind,
    width: Option<u32>,
    height: Option<u32>,
    keep_ratio: bool,
    quality: Option<u8>,
) -> Result<Vec<u8>, ApiError> {
    let img = decode(bytes, input_kind)?;
    let (w, h) = img.dimensions();
    let (tw, th) = target_size(w, h, width, height, keep_ratio);
    let out = if tw != w || th != h {
        resize(&img, tw, th)
    } else {
        img
    };
    encode(&out, out_format, quality)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(w: u32, h: u32) -> ImageBuffer<Rgba<u8>, Vec<u8>> {
        ImageBuffer::from_fn(w, h, |x, y| Rgba([(x * 3) as u8, (y * 5) as u8, 128, 255]))
    }

    fn encode_for_test(img: &ImageBuffer<Rgba<u8>, Vec<u8>>, fmt: FileKind) -> Vec<u8> {
        encode(img, fmt, None).unwrap()
    }

    #[test]
    fn image_format_maps_all_kinds() {
        assert_eq!(image_format(FileKind::Jpg).unwrap(), image::ImageFormat::Jpeg);
        assert_eq!(image_format(FileKind::Png).unwrap(), image::ImageFormat::Png);
        assert_eq!(image_format(FileKind::Bmp).unwrap(), image::ImageFormat::Bmp);
        for k in [FileKind::Pdf, FileKind::Md] {
            let e = image_format(k).unwrap_err();
            assert_eq!(e.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
    }

    #[test]
    fn decode_png_jpg_bmp_all_work() {
        let img = sample(20, 10);
        let png = encode_for_test(&img, FileKind::Png);
        let jpg = encode_for_test(&img, FileKind::Jpg);
        let bmp = encode_for_test(&img, FileKind::Bmp);

        assert_eq!(decode(&png, FileKind::Png).unwrap().dimensions(), (20, 10));
        assert_eq!(decode(&jpg, FileKind::Jpg).unwrap().dimensions(), (20, 10));
        assert_eq!(decode(&bmp, FileKind::Bmp).unwrap().dimensions(), (20, 10));
    }

    #[test]
    fn decode_invalid_bytes_is_bad_request() {
        let e = decode(b"not-an-image", FileKind::Png).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn decode_wrong_kind_is_unsupported() {
        let e = decode(b"x", FileKind::Pdf).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[test]
    fn target_size_preserves_aspect() {
        assert_eq!(target_size(100, 50, Some(50), None, false), (50, 25));
        assert_eq!(target_size(100, 50, None, Some(10), false), (20, 10));
        assert_eq!(target_size(100, 50, Some(10), Some(10), false), (10, 10));
        assert_eq!(target_size(100, 50, None, None, false), (100, 50));
        assert_eq!(target_size(100, 50, Some(0), Some(0), false), (1, 1));
    }

    #[test]
    fn target_size_keep_ratio_contains_in_box() {
        // keep_ratio=true + both dimensions -> "contain": fit the box, aspect ratio preserved
        // keep_ratio=true + оба размера → «вписать»: влезть в рамку, пропорции сохранены
        assert_eq!(target_size(100, 50, Some(10), Some(10), true), (10, 5));
        assert_eq!(target_size(100, 50, Some(50), Some(100), true), (50, 25));
        assert_eq!(target_size(100, 50, Some(5), Some(100), true), (5, 3));
        // degenerate box -> (1, 1)
        // вырожденная рамка → (1, 1)
        assert_eq!(target_size(100, 50, Some(0), Some(0), true), (1, 1));
        // only one dimension: keep_ratio has no effect, aspect ratio is derived
        // только одно измерение: keep_ratio не действует, пропорции выводятся
        assert_eq!(target_size(100, 50, Some(50), None, true), (50, 25));
        assert_eq!(target_size(100, 50, None, Some(10), true), (20, 10));
        // none: unchanged
        // ничего: без изменений
        assert_eq!(target_size(100, 50, None, None, true), (100, 50));
    }

    #[test]
    fn resize_changes_dimensions() {
        let img = sample(100, 100);
        let r = resize(&img, 50, 25);
        assert_eq!(r.dimensions(), (50, 25));
    }

    #[test]
    fn encode_all_formats_produce_bytes() {
        let img = sample(8, 8);
        for f in [FileKind::Jpg, FileKind::Png, FileKind::Bmp] {
            let bytes = encode(&img, f, None).unwrap();
            assert!(!bytes.is_empty());
        }
        // the quality-parameter path (JPEG)
        // путь с параметром quality (JPEG)
        let _ = encode(&img, FileKind::Jpg, Some(50)).unwrap();
        // unsupported format
        // неподдерживаемый формат
        let e = encode(&img, FileKind::Md, None).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[test]
    fn transform_pipeline_decodes_resizes_encodes() {
        let img = sample(120, 80);
        let png = encode_for_test(&img, FileKind::Png);

        let out = transform(&png, FileKind::Png, FileKind::Jpg, Some(30), Some(20), false, Some(80)).unwrap();
        assert!(!out.is_empty());
        let d = decode(&out, FileKind::Jpg).unwrap();
        assert_eq!(d.dimensions(), (30, 20));

        // keep_ratio=true + both dimensions -> contain: 120x80 into a 30x30 box -> 30x20
        // keep_ratio=true + оба размера → вписать: 120x80 в рамку 30x30 → 30x20
        let out = transform(&png, FileKind::Png, FileKind::Jpg, Some(30), Some(30), true, Some(80)).unwrap();
        let d = decode(&out, FileKind::Jpg).unwrap();
        assert_eq!(d.dimensions(), (30, 20));

        // same-size path: the resize call is skipped
        // путь того же размера: вызов resize не нужен
        let out = transform(&png, FileKind::Png, FileKind::Bmp, None, None, false, None).unwrap();
        let d = decode(&out, FileKind::Bmp).unwrap();
        assert_eq!(d.dimensions(), (120, 80));
    }
}
