//! Barcode / QR recognition on the pure-Rust `zedbar` decoder — no C toolchain,
//! no runtime native library, fully offline.
//!
//! This module is a thin, safe, stateless wrapper over `zedbar`: a `Scanner`
//! and an `Image` are created for a single call and dropped on every exit path,
//! so no pool or lock is needed.
//!
//! Decoding works on an RGBA frame: `zedbar` composites any transparency over
//! white before the grayscale conversion, so a code drawn on a transparent
//! background (the usual shape of one rendered from SVG) is not lost to a
//! black-on-black conversion.
//!
//! Распознавание штрих- и QR-кодов на чисторустовом декодере `zedbar` — без
//! C-тулчейна и внешних рантайм-библиотек, полностью офлайн.
//!
//! Модуль — тонкая безопасная обёртка над `zedbar`: сканер и изображение
//! создаются на один вызов и освобождаются на каждом пути выхода, поэтому пул
//! и блокировки не нужны.
//!
//! Декодирование работает с RGBA-кадром: `zedbar` сначала композитирует любую
//! прозрачность на белый фон, затем переводит изображение в grayscale — код на
//! прозрачном фоне (обычная форма кода, отрендеренного из SVG) не теряется.

use serde::Serialize;

use zedbar::{DecoderConfig, Image, Scanner, SymbolType};
use zedbar::symbol::Symbol;

use crate::error::ApiError;

/// A decoded barcode / QR symbol.
///
/// Распознанный штрих- или QR-код.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Barcode {
    /// Symbology name: "ean13", "qr", "code128", ...
    ///
    /// Имя символа: "ean13", "qr", "code128", ...
    #[serde(rename = "type")]
    pub ty: String,
    /// The decoded payload (the human/numeric data of the code).
    ///
    /// Расшифрованные данные кода.
    pub value: String,
    /// Bounding box of the symbol in image pixels, if the decoder reported a
    /// location.
    ///
    /// Границы кода в пикселях изображения, если декодер сообщил позицию.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
}

/// Pixel bounding box: top-left corner (x, y) and size (w, h).
///
/// Границы в пикселях: левый верхний угол (x, y) и размер (w, h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct BBox {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Map a normalised user-facing format token to the `zedbar` symbologies that
/// must be enabled to decode it. The EAN family is driven by one shared
/// decoder, so a variant label (UPC-A/UPC-E, ISBN-13) also needs its EAN base
/// enabled alongside it.
///
/// Соответствие токена формата из запроса набору символов zedbar, которые нужно
/// включить для его декодирования. Семейство EAN обслуживает один общий
/// декодер, поэтому вариантные метки (UPC-A/UPC-E, ISBN-13) требуют ещё и
/// включённой EAN-базы.
fn symbologies_for(token: &str) -> Option<Vec<SymbolType>> {
    Some(match token {
        "ean8" => vec![SymbolType::Ean8],
        "ean13" => vec![SymbolType::Ean13],
        "upca" => vec![SymbolType::Ean13, SymbolType::Upca],
        "upce" => vec![SymbolType::Ean8, SymbolType::Upce],
        "isbn10" => vec![SymbolType::Isbn10],
        "isbn13" => vec![SymbolType::Ean13, SymbolType::Isbn13],
        "itf" | "i25" => vec![SymbolType::I25],
        "databar" => vec![SymbolType::Databar],
        "databar_expanded" | "databarexpanded" => vec![SymbolType::DatabarExp],
        "codabar" => vec![SymbolType::Codabar],
        "code39" => vec![SymbolType::Code39],
        "code93" => vec![SymbolType::Code93],
        "code128" => vec![SymbolType::Code128],
        "qr" | "qrcode" => vec![SymbolType::QrCode],
        "sq" | "sqcode" => vec![SymbolType::SqCode],
        _ => return None,
    })
}

/// The allowed user-facing format tokens, for error messages.
///
/// Допустимые токены форматов для сообщений об ошибке.
const FORMAT_TOKENS: &[&str] = &[
    "ean8", "ean13", "upca", "upce", "isbn10", "isbn13", "itf", "databar",
    "databar_expanded", "codabar", "code39", "code93", "code128", "qr", "sq",
];

/// The list of allowed format names, for error messages.
///
/// Список допустимых имён форматов для сообщений об ошибке.
fn allowed_formats() -> String {
    FORMAT_TOKENS.join(",")
}

/// Parse a comma-separated `formats` value into the `zedbar` symbologies to
/// enable.
///
/// Returns an error on an unknown token or an empty value. Tokens are
/// case-insensitive, tolerate surrounding whitespace, and may use dashes
/// (`EAN-13`, `QR-Code`). `i25` is an alias of `itf`.
///
/// Разбирает `formats` (список через запятую) в символы zedbar для включения.
///
/// Возвращает ошибку на неизвестном токене или пустом значении. Токены
/// нечувствительны к регистру, допускают пробелы и дефисы (`EAN-13`,
/// `QR-Code`); `i25` — алиас `itf`.
pub fn parse_formats(input: &str) -> Result<Vec<SymbolType>, ApiError> {
    let mut out: Vec<SymbolType> = Vec::new();
    for raw in input.split(',') {
        let token = raw.trim().to_ascii_lowercase().replace('-', "");
        if token.is_empty() {
            continue;
        }
        match symbologies_for(&token) {
            Some(syms) => {
                for st in syms {
                    if !out.contains(&st) {
                        out.push(st);
                    }
                }
            }
            None => {
                return Err(ApiError::bad_request(format!(
                    "неизвестный формат '{token}' (допустимые: {}) / unknown format '{token}' (allowed: {})",
                    allowed_formats(),
                    allowed_formats(),
                )))
            }
        }
    }
    if out.is_empty() {
        return Err(ApiError::bad_request(
            "задайте хотя бы один 'formats' (например: 'qr,code128') / provide at least one 'formats' (e.g. 'qr,code128')",
        ));
    }
    Ok(out)
}

/// Build the decoder configuration for a scan.
///
/// `formats` is the list of symbologies to enable; `None` means "everything
/// the library can decode", including the opt-in UPC/ISBN variant labels of
/// the EAN family (which [`DecoderConfig::all`] leaves out).
///
/// Собирает конфигурацию декодера. `formats` — список символов; `None` —
/// всё, что умеет библиотека, включая вариантные метки UPC/ISBN семейства
/// EAN (их [`DecoderConfig::all`] не включает).
fn build_config(formats: Option<&[SymbolType]>) -> DecoderConfig {
    match formats {
        Some(list) => {
            let mut cfg = DecoderConfig::new();
            for st in list {
                cfg = cfg.enable_type(*st);
            }
            cfg
        }
        None => DecoderConfig::all()
            .enable_type(SymbolType::Upca)
            .enable_type(SymbolType::Upce)
            .enable_type(SymbolType::Isbn10)
            .enable_type(SymbolType::Isbn13),
    }
}

/// Map a `zedbar` symbol type to the user-facing name used in the response.
///
/// Соответствие типа символа zedbar имени, выставляемого в ответе.
fn sym_name(st: SymbolType) -> &'static str {
    match st {
        SymbolType::Ean8 => "ean8",
        SymbolType::Ean13 => "ean13",
        SymbolType::Upca => "upca",
        SymbolType::Upce => "upce",
        SymbolType::Isbn10 => "isbn10",
        SymbolType::Isbn13 => "isbn13",
        SymbolType::I25 => "itf",
        SymbolType::Databar => "databar",
        SymbolType::DatabarExp => "databar_expanded",
        SymbolType::Codabar => "codabar",
        SymbolType::Code39 => "code39",
        SymbolType::Code93 => "code93",
        SymbolType::Code128 => "code128",
        SymbolType::QrCode => "qr",
        SymbolType::SqCode => "sq",
        SymbolType::Ean2 => "ean2",
        SymbolType::Ean5 => "ean5",
        _ => "unknown",
    }
}

/// Convert one decoded `zedbar` symbol into the API shape.
///
/// Преобразует один распознанный символ zedbar в форму ответа.
fn symbol_to_barcode(sym: &Symbol) -> Barcode {
    Barcode {
        ty: sym_name(sym.symbol_type()).to_string(),
        value: String::from_utf8_lossy(sym.data()).into_owned(),
        bbox: sym.bounds().map(|b| BBox {
            x: b.x,
            y: b.y,
            w: b.width,
            h: b.height,
        }),
    }
}

/// Scan an RGBA frame for barcodes / QR codes.
///
/// `formats` is the list of symbologies to enable; `None` means "all".
/// Returns the decoded symbols in scan order (possibly empty).
///
/// Сканирует RGBA-кадр. `formats` — список символов для включения; `None` —
/// все. Возвращает распознанные символы в порядке сканирования (может быть
/// пустым).
pub fn scan_image(
    rgba: image::ImageBuffer<image::Rgba<u8>, Vec<u8>>,
    formats: Option<&[SymbolType]>,
) -> Result<Vec<Barcode>, ApiError> {
    let dynamic = image::DynamicImage::ImageRgba8(rgba);
    // An RGBA `ImageBuffer` always has a consistent width*height (its buffer
    // is exactly `width*height` pixels by construction), so `from_dynamic`
    // cannot fail here — the same reasoning as the render `.expect`s in the
    // handlers.
    // RGBA-`ImageBuffer` всегда согласован по width*height (его буфер — ровно
    // width*height пикселей по построению), поэтому `from_dynamic` здесь не
    // может упасть — то же обоснование, что и у `.expect` рендеринга в
    // хендлерах.
    let mut zimg = Image::from_dynamic(&dynamic)
        .expect("an RGBA ImageBuffer always has a consistent width*height");

    let mut scanner = Scanner::with_config(build_config(formats));
    let result = scanner.scan(&mut zimg);

    Ok(result.symbols().iter().map(symbol_to_barcode).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn sym_name_maps_all_known_types() {
        // Every symbology variant maps to its user-facing name.
        // Каждый вариант символа отображается в своё имя.
        assert_eq!(sym_name(SymbolType::Ean8), "ean8");
        assert_eq!(sym_name(SymbolType::Ean13), "ean13");
        assert_eq!(sym_name(SymbolType::Upca), "upca");
        assert_eq!(sym_name(SymbolType::Upce), "upce");
        assert_eq!(sym_name(SymbolType::Isbn10), "isbn10");
        assert_eq!(sym_name(SymbolType::Isbn13), "isbn13");
        assert_eq!(sym_name(SymbolType::I25), "itf");
        assert_eq!(sym_name(SymbolType::Databar), "databar");
        assert_eq!(sym_name(SymbolType::DatabarExp), "databar_expanded");
        assert_eq!(sym_name(SymbolType::Codabar), "codabar");
        assert_eq!(sym_name(SymbolType::Code39), "code39");
        assert_eq!(sym_name(SymbolType::Code93), "code93");
        assert_eq!(sym_name(SymbolType::Code128), "code128");
        assert_eq!(sym_name(SymbolType::QrCode), "qr");
        assert_eq!(sym_name(SymbolType::SqCode), "sq");
        assert_eq!(sym_name(SymbolType::Ean2), "ean2");
        assert_eq!(sym_name(SymbolType::Ean5), "ean5");
        // The non-symbology states fall through to "unknown".
        // Не-символьные состояния падают в "unknown".
        assert_eq!(sym_name(SymbolType::None), "unknown");
        assert_eq!(sym_name(SymbolType::Partial), "unknown");
        assert_eq!(sym_name(SymbolType::Composite), "unknown");
    }

    #[test]
    fn parse_formats_accepts_known_tokens_and_dedupes() {
        let syms = parse_formats("qr, code128 ,QR, ean13").unwrap();
        assert!(syms.contains(&SymbolType::QrCode));
        assert!(syms.contains(&SymbolType::Code128));
        assert!(syms.contains(&SymbolType::Ean13));
        // QR listed twice collapses to one entry.
        assert_eq!(syms.iter().filter(|&&s| s == SymbolType::QrCode).count(), 1);
    }

    #[test]
    fn parse_formats_accepts_aliases_and_dashes() {
        assert_eq!(parse_formats("i25").unwrap(), vec![SymbolType::I25]);
        assert_eq!(parse_formats("qrcode").unwrap(), vec![SymbolType::QrCode]);
        assert_eq!(parse_formats("sqcode").unwrap(), vec![SymbolType::SqCode]);
        assert_eq!(parse_formats("EAN-13").unwrap(), vec![SymbolType::Ean13]);
        assert_eq!(
            parse_formats("DataBar-Expanded").unwrap(),
            vec![SymbolType::DatabarExp]
        );
        // A variant label pulls in its EAN base too.
        let upca = parse_formats("upca").unwrap();
        assert!(upca.contains(&SymbolType::Upca));
        assert!(upca.contains(&SymbolType::Ean13));
    }

    #[test]
    fn parse_formats_rejects_unknown_token() {
        let e = parse_formats("qr,datamatrix").unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.message.contains("datamatrix"), "got: {}", e.message);
        assert!(e.message.contains("unknown format"), "got: {}", e.message);
    }

    #[test]
    fn parse_formats_rejects_empty() {
        let e = parse_formats("  ,  ").unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert!(e.message.contains("at least one"), "got: {}", e.message);
    }

    #[test]
    fn allowed_formats_lists_every_token() {
        let list = allowed_formats();
        for name in FORMAT_TOKENS {
            assert!(list.contains(name), "missing {name} in '{list}'");
        }
    }

    /// Decode a real EAN-13 fixture and check type + payload.
    #[test]
    fn scans_ean13_fixture() {
        let bytes = std::fs::read("tests/fixtures/barcode_ean13.png").unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        let found = scan_image(img, None).unwrap();
        assert!(!found.is_empty(), "EAN-13 fixture must decode");
        let ean = found.iter().find(|b| b.ty == "ean13").expect("ean13 present");
        assert!(!ean.value.is_empty());
        assert!(ean.bbox.is_some(), "position tracking should yield a box");
    }

    /// A blank image must decode to zero symbols, not an error.
    #[test]
    fn blank_image_yields_no_symbols() {
        let img = image::ImageBuffer::from_pixel(64, 64, image::Rgba([255, 255, 255, 255]));
        let found = scan_image(img, None).unwrap();
        assert!(found.is_empty());
    }

    /// Enabling only QR must suppress a Code-128 code.
    #[test]
    fn format_filter_suppresses_other_symbologies() {
        let bytes = std::fs::read("tests/fixtures/barcode_code128.png").unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        let all = scan_image(img.clone(), None).unwrap();
        assert!(!all.is_empty(), "Code-128 fixture must decode");
        let qr_only = scan_image(img, Some(&[SymbolType::QrCode])).unwrap();
        // `qr_only` must be empty, so any lazy check over it (`.all`) would
        // never invoke its predicate — the `is_empty` assert is the real one.
        assert!(qr_only.is_empty(), "a Code-128 image must not decode as QR");
    }

    /// Decoding a QR fixture yields a payload and a non-negative extent.
    /// The QR decoder records the four corner points, so a bounding box is
    /// always present.
    ///
    /// Распознавание QR-фикстуры даёт данные и неотрицательные границы:
    /// QR-декодер записывает четыре угловые точки, поэтому границы всегда
    /// присутствуют.
    #[test]
    fn scans_qr_fixture_with_payload() {
        let bytes = std::fs::read("tests/fixtures/barcode_qr.png").unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        let found = scan_image(img, None).unwrap();
        let qr = found.iter().find(|b| b.ty == "qr").expect("qr present");
        assert!(!qr.value.is_empty());
        let bbox = qr.bbox.expect("the QR decoder records corner points");
        assert!(bbox.w > 0 && bbox.h > 0);
    }
}
