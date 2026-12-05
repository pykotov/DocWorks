//! Temp-file management: creation, lookup, and deletion of client-visible
//! files under `DOCWORKS_FILE_ROOT`.
//!
//! File names are always relative to `DOCWORKS_FILE_ROOT` and use forward
//! slashes in the API: `<id>.<ext>` for anonymous files and
//! `<temp_id>/<id>.<ext>` for files belonging to a named group, so the whole
//! group can be deleted in one action.
//!
//! There is no listing endpoint. File names are unguessable because they are
//! generated with a CSPRNG (16 random bytes, 32 hex chars).
//!
//! Управление временными файлами: создание, поиск и удаление файлов,
//! видимых клиенту, в каталоге `DOCWORKS_FILE_ROOT`.
//!
//! Имена файлов всегда задаются относительно `DOCWORKS_FILE_ROOT` и используют
//! прямые слэши в API: `<id>.<ext>` для безымянных файлов и
//! `<temp_id>/<id>.<ext>` для файлов, относящихся к именованной группе,
//! чтобы позже можно было удалить всю группу одним действием.
//!
//! Эндпоинта листинга нет. Имена unguessable: генерируются CSPRNG
//! (16 случайных байт, 32 hex-символа).
use std::path::{Path, PathBuf};

use crate::error::ApiError;

/// Generate a new temp-file id using a cryptographically secure RNG:
/// 16 random bytes rendered as 32 lowercase hex characters.
///
/// Генерация нового id временного файла: 16 байт CSPRNG → 32 hex-символа.
pub fn new_temp_id() -> String {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf).expect("CSPRNG unavailable / CSPRNG недоступен");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Validate a client-supplied temp-group id: non-empty, only
/// `[A-Za-z0-9_-]` (anything else could escape the root tree).
///
/// Проверка id группы временных файлов: непустое, только `[A-Za-z0-9_-]`.
pub fn validate_temp_id(id: &str) -> Result<(), ApiError> {
    if id.is_empty() {
        return Err(ApiError::bad_request(
            "«temp_id» не должен быть пустым / 'temp_id' must not be empty",
        ));
    }
    if !id
        .bytes()
        .all(|b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
    {
        return Err(ApiError::bad_request(
            "«temp_id» может содержать только [A-Za-z0-9_-] / 'temp_id' may only contain [A-Za-z0-9_-]",
        ));
    }
    Ok(())
}

/// Determine the file extension from its bytes: `%PDF` header → `pdf`,
/// otherwise image-signature detection; 415 if unrecognised.
///
/// Определение расширения по байтам: `%PDF` → `pdf`, иначе — распознавание
/// сигнатуры изображения; 415, если тип не распознан.
pub fn sniff_extension(bytes: &[u8]) -> Result<String, ApiError> {
    if bytes.starts_with(b"%PDF") {
        return Ok("pdf".to_string());
    }
    let ext = match ::image::guess_format(bytes) {
        Ok(::image::ImageFormat::Png) => "png",
        Ok(::image::ImageFormat::Jpeg) => "jpg",
        Ok(::image::ImageFormat::Bmp) => "bmp",
        _ => {
            return Err(ApiError::unsupported_media(
                "неизвестный тип файла в «data» (ожидался PDF или .jpg/.png/.bmp) / unknown file type in 'data' (expected PDF or .jpg/.png/.bmp)",
            ))
        }
    };
    Ok(ext.to_string())
}

/// Resolve a client-supplied temp-file name (relative to `DOCWORKS_FILE_ROOT`)
/// to an absolute path that is guaranteed to stay inside the root.
///
/// Validation rules:
/// - no empty segments (rejects `//`, leading/trailing slashes)
/// - no `..` segments
/// - no `:` in any segment (rejects drive letters like `C:foo`)
///
/// Разрешение имени временного файла (относительно `DOCWORKS_FILE_ROOT`)
/// в абсолютный путь, гарантированно остающийся внутри корня.
///
/// Правила валидации:
/// - пустые сегменты запрещены (`//`, слэши по краям)
/// - сегменты `..` запрещены
/// - символ `:` запрещён во всех сегментах (запрет drive-приводов)
pub fn resolve_temp_name(root: &Path, name: &str) -> Result<PathBuf, ApiError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "пустое имя временного файла / empty temp-file name",
        ));
    }
    let segs: Vec<&str> = name.split(['/', '\\']).collect();
    if segs.iter().any(|s| s.is_empty())
        || segs.iter().any(|s| *s == "..")
        || segs.iter().any(|s| s.contains(':'))
    {
        return Err(ApiError::bad_request(
            "некорректное имя временного файла / invalid temp-file name",
        ));
    }
    let mut p = root.to_path_buf();
    for s in &segs {
        p = p.join(s);
    }
    Ok(p)
}

/// Create `<root>/<[temp_id/]id>.<ext>` with the given bytes;
/// returns the name relative to `DOCWORKS_FILE_ROOT` (slash-separated).
///
/// Создание `<root>/<[temp_id/]id>.<ext>`; возврат имени относительно
/// `DOCWORKS_FILE_ROOT` (разделитель — слэш).
pub fn create_temp_file(
    root: &Path,
    temp_id: Option<&str>,
    id: &str,
    ext: &str,
    bytes: Vec<u8>,
) -> Result<String, ApiError> {
    let (dir, name) = match temp_id {
        Some(tid) => {
            validate_temp_id(tid)?;
            (root.join(tid), format!("{tid}/{id}.{ext}"))
        }
        None => (root.to_path_buf(), format!("{id}.{ext}")),
    };
    std::fs::create_dir_all(&dir).map_err(|e| {
        ApiError::internal(format!(
            "не удалось создать каталог «{}»: {e} / failed to create directory '{}': {e}",
            dir.display(),
            dir.display()
        ))
    })?;
    let path = root.join(&name);
    std::fs::write(&path, bytes).map_err(|e| {
        ApiError::internal(format!(
            "не удалось записать «{}»: {e} / failed to write '{}': {e}",
            path.display(),
            path.display()
        ))
    })?;
    Ok(name)
}

/// Delete `<root>/.../<name>`; 404 if the file does not exist.
///
/// The parent group directory is also removed if it becomes empty.
///
/// Удаление `<root>/.../<name>`; 404, если файла нет.
///
/// Каталог группы также удаляется, если снова оказался пустым.
pub fn delete_temp_file(root: &Path, name: &str) -> Result<(), ApiError> {
    let path = resolve_temp_name(root, name)?;
    if !path.is_file() {
        return Err(ApiError::not_found(format!(
            "временный файл «{name}» не найден / temp file '{name}' not found"
        )));
    }
    std::fs::remove_file(&path).map_err(|e| {
        ApiError::internal(format!(
            "не удалось удалить «{}»: {e} / failed to delete '{}': {e}",
            path.display(),
            path.display()
        ))
    })?;
    // If the parent is a group directory (not the root itself), try to remove it.
    // Родительский каталог группы удаляется, если он не сам корень.
    let parent = path
        .parent()
        .expect("temp-file path always has a parent directory");
    if parent != root {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
}

/// Delete the whole group `<root>/<temp_id>`; 404 if it does not exist.
///
/// Удаление всей группы `<root>/<temp_id>`; 404, если её нет.
pub fn delete_temp_files_by_id(root: &Path, temp_id: &str) -> Result<(), ApiError> {
    validate_temp_id(temp_id)?;
    let dir = root.join(temp_id);
    if !dir.is_dir() {
        return Err(ApiError::not_found(format!(
            "группа временных файлов «{temp_id}» не найдена / temp-file group '{temp_id}' not found"
        )));
    }
    std::fs::remove_dir_all(&dir).map_err(|e| {
        ApiError::internal(format!(
            "не удалось удалить группу «{}»: {e} / failed to delete group '{}': {e}",
            dir.display(),
            dir.display()
        ))
    })
}

/// Read `<root>/.../<name>`; 404 if the file does not exist.
///
/// Чтение `<root>/.../<name>`; 404, если файла нет.
pub fn read_temp_file(root: &Path, name: &str) -> Result<Vec<u8>, ApiError> {
    let path = resolve_temp_name(root, name)?;
    if !path.is_file() {
        return Err(ApiError::not_found(format!(
            "временный файл «{name}» не найден / temp file '{name}' not found"
        )));
    }
    std::fs::read(&path).map_err(|e| {
        ApiError::internal(format!(
            "не удалось прочитать «{}»: {e} / failed to read '{}': {e}",
            path.display(),
            path.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    fn root_for(test: &str) -> PathBuf {
        let r = std::env::temp_dir().join(format!("dw-t-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&r).unwrap();
        r
    }

    #[test]
    fn new_temp_id_is_hex_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let id = new_temp_id();
            assert_eq!(id.len(), 32, "expected 32 hex chars, got {id}");
            assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(seen.insert(id.clone()), "duplicate id: {id}");
        }
    }

    #[test]
    fn validate_temp_id_enforces_charset() {
        assert!(validate_temp_id("abc-123_X").is_ok());
        assert_eq!(validate_temp_id("").unwrap_err().status, StatusCode::BAD_REQUEST);
        for bad in ["a/b", "a\\b", "a b", "a.b", "..", "a+b", "é"] {
            assert_eq!(validate_temp_id(bad).unwrap_err().status, StatusCode::BAD_REQUEST);
        }
    }

    #[test]
    fn sniff_extension_recognises_pdf_and_images() {
        use crate::files::FileKind;
        use ::image::{ImageBuffer, Rgba};
        let img = ImageBuffer::from_pixel(2, 2, Rgba([1, 2, 3, 255]));
        assert_eq!(sniff_extension(b"%PDF-1.4 x").unwrap(), "pdf");
        assert_eq!(sniff_extension(&crate::image::encode(&img, FileKind::Png, None).unwrap()).unwrap(), "png");
        assert_eq!(sniff_extension(&crate::image::encode(&img, FileKind::Jpg, None).unwrap()).unwrap(), "jpg");
        assert_eq!(sniff_extension(&crate::image::encode(&img, FileKind::Bmp, None).unwrap()).unwrap(), "bmp");
        let e = sniff_extension(b"plain text").unwrap_err();
        assert_eq!(e.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[test]
    fn resolve_temp_name_keeps_paths_inside_root() {
        let root = root_for("resolve");
        let p = resolve_temp_name(&root, "abc-1.png").unwrap();
        assert_eq!(p, root.join("abc-1.png"));
        let p = resolve_temp_name(&root, "g/file.png").unwrap();
        assert_eq!(p, root.join("g").join("file.png"));
        for bad in [
            "  ",
            "../x.png",
            "a//b.png",
            "a\\..\\x",
            "/abs.png",
            "C:x",
            "a:b.png",
        ] {
            assert_eq!(
                resolve_temp_name(&root, bad).unwrap_err().status,
                StatusCode::BAD_REQUEST
            );
        }
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn create_temp_file_with_and_without_group() {
        let root = root_for("create");
        let name = create_temp_file(&root, None, "abc", "png", b"DATA".to_vec()).unwrap();
        assert!(name.ends_with(".png"), "name was: {name}");
        assert_eq!(std::fs::read(root.join(&name)).unwrap(), b"DATA");

        let name = create_temp_file(&root, Some("grp-1"), "abc", "jpg", b"J".to_vec()).unwrap();
        assert!(name.starts_with("grp-1/"), "name was: {name}");
        assert_eq!(std::fs::read(root.join(&name)).unwrap(), b"J");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn create_temp_file_rejects_bad_group_and_surfaces_io_errors() {
        let root = root_for("create-err");
        assert_eq!(
            create_temp_file(&root, Some("a/b"), "x", "png", Vec::new()).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            create_temp_file(&root, Some(""), "x", "png", Vec::new()).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        // `<root>/grp` exists as a *file* → create_dir_all fails → 500
        std::fs::write(root.join("grp"), b"blocker").unwrap();
        let e = create_temp_file(&root, Some("grp"), "x", "png", Vec::new()).unwrap_err();
        assert_eq!(e.status, StatusCode::INTERNAL_SERVER_ERROR);
        // `<root>/grp/x.png` exists as a *directory* → fs::write fails → 500
        std::fs::remove_file(root.join("grp")).unwrap();
        std::fs::create_dir_all(root.join("grp").join("x.png")).unwrap();
        let e = create_temp_file(&root, Some("grp"), "x", "png", Vec::new()).unwrap_err();
        assert_eq!(e.status, StatusCode::INTERNAL_SERVER_ERROR);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn delete_temp_file_by_name() {
        let root = root_for("delete-name");
        // 404 if the file does not exist
        let e = delete_temp_file(&root, "nope.png").unwrap_err();
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        // anonymous file at root: parent == root (rmdir not called)
        let name = create_temp_file(&root, None, "a", "png", b"1".to_vec()).unwrap();
        assert!(delete_temp_file(&root, &name).is_ok());
        assert!(!root.join("a.png").exists());
        // file in a group: empty group dir is removed if possible
        let name = create_temp_file(&root, Some("g1"), "b", "png", b"2".to_vec()).unwrap();
        assert!(delete_temp_file(&root, &name).is_ok());
        assert!(!root.join("g1").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn delete_temp_files_by_id_rules() {
        let root = root_for("delete-id");
        assert_eq!(delete_temp_files_by_id(&root, "a b").unwrap_err().status, StatusCode::BAD_REQUEST);
        let e = delete_temp_files_by_id(&root, "missing").unwrap_err();
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        let _ = create_temp_file(&root, Some("grp"), "a", "png", b"x".to_vec()).unwrap();
        let _ = create_temp_file(&root, Some("grp"), "b", "png", b"x".to_vec()).unwrap();
        assert!(delete_temp_files_by_id(&root, "grp").is_ok());
        assert!(!root.join("grp").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn read_temp_file_rules() {
        let root = root_for("read");
        let e = read_temp_file(&root, "nope.png").unwrap_err();
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        let name = create_temp_file(&root, Some("g"), "c", "bmp", b"BYTES".to_vec()).unwrap();
        assert_eq!(read_temp_file(&root, &name).unwrap(), b"BYTES");
        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(windows)]
    #[test]
    fn read_and_delete_surface_io_errors_as_internal() {
        // Open the file without share flags so concurrent open/read/delete
        // requests are denied by the OS (FILE_SHARE_NONE).
        use std::os::windows::fs::OpenOptionsExt;
        let root = root_for("io-err");
        let p = root.join("locked.png");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&p, b"DATA").unwrap();
        let _locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();

        let name = "locked.png".to_string();
        assert_eq!(
            read_temp_file(&root, &name).unwrap_err().status,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            delete_temp_file(&root, &name).unwrap_err().status,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        drop(_locked);
        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(windows)]
    #[test]
    fn delete_by_id_surfaces_io_errors_as_internal() {
        // Block a file inside the group (no share flags) so that
        // remove_dir_all cannot delete it and the whole-group deletion
        // fails.
        use std::os::windows::fs::OpenOptionsExt;
        let root = root_for("io-err-dir");
        let group = root.join("g1");
        std::fs::create_dir_all(&group).unwrap();
        let f = group.join("a.png");
        std::fs::write(&f, b"X").unwrap();
        let _locked = std::fs::OpenOptions::new().read(true).share_mode(0).open(&f).unwrap();

        let e = delete_temp_files_by_id(&root, "g1").unwrap_err();
        assert_eq!(e.status, StatusCode::INTERNAL_SERVER_ERROR);
        drop(_locked);
        std::fs::remove_dir_all(&root).ok();
    }
}
