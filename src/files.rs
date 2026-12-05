use std::path::{Path, PathBuf};

use crate::error::ApiError;

/// Input file types the API understands; determined by file extension.
///
/// Виды входных файлов, которые понимает API; определяется по расширению файла.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Pdf,
    Jpg,
    Png,
    Bmp,
    Md,
    Docx,
}

/// Resolve a client-supplied path relative to `root`, with traversal
/// protection (the resolved path must stay inside `root`).
///
/// Разрешение пути, переданного клиентом, относительно `root`,
/// с запретом выхода за пределы корня (path traversal).
pub fn resolve_path(root: &Path, input: &str) -> Result<PathBuf, ApiError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(ApiError::bad_request(
            "пустой путь к файлу / empty file path",
        ));
    }

    // Reject `..` segments early: canonicalize() on a missing path would
    // give a 404, but a `..` segment is a client error.
    // Сегменты '..' отклоняем сразу: это ошибка клиента.
    if input.split(|c| c == '/' || c == '\\').any(|seg| seg == "..") {
        return Err(ApiError::bad_request(
            "путь не должен содержать сегменты '..' / path must not contain '..' segments",
        ));
    }

    let candidate = root.join(input);

    let canon_root = root
        .canonicalize()
        .map_err(|_| {
            ApiError::not_found(format!(
                "корневой каталог файлов «{}» не существует / file root '{}' does not exist",
                root.display(),
                root.display()
            ))
        })?;

    let canon = candidate
        .canonicalize()
        .map_err(|_| {
            ApiError::not_found(format!(
                "файл «{input}» не найден / file '{input}' not found"
            ))
        })?;

    if !canon.starts_with(&canon_root) {
        return Err(ApiError::bad_request(
            "путь выходит за пределы разрешённого корневого каталога / path escapes the allowed root directory",
        ));
    }

    Ok(canon)
}

/// Classify a file by its extension (lowercased).
///
/// Классификация файла по расширению в нижнем регистре.
pub fn file_kind(path: &Path) -> Option<FileKind> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("pdf") => Some(FileKind::Pdf),
        Some("jpg") | Some("jpeg") => Some(FileKind::Jpg),
        Some("png") => Some(FileKind::Png),
        Some("bmp") => Some(FileKind::Bmp),
        Some("md") | Some("markdown") => Some(FileKind::Md),
        Some("docx") => Some(FileKind::Docx),
        _ => None,
    }
}

/// Check that `path` is a readable file of one of the supported kinds.
///
/// Проверяет, что `path` — читаемый файл одного из поддерживаемых видов.
pub fn read_file(path: &Path, kind: FileKind) -> Result<Vec<u8>, ApiError> {
    if !path.is_file() {
        return Err(ApiError::not_found(format!(
            "файл «{}» не является обычным файлом / '{}' is not a regular file",
            path.display(),
            path.display()
        )));
    }
    if let Some(actual) = file_kind(path) {
        if actual != kind {
            return Err(ApiError::unsupported_media(format!(
                "«{}» не похож на файл {:?} (расширение не совпадает) / '{}' does not look like a {:?} file (extension mismatch)",
                path.display(),
                kind,
                path.display(),
                kind
            )));
        }
    }
    std::fs::read(path).map_err(|e| {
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

    #[test]
    fn file_kind_recognizes_all_supported_extensions() {
        assert_eq!(file_kind(Path::new("a.pdf")), Some(FileKind::Pdf));
        assert_eq!(file_kind(Path::new("a.JPG")), Some(FileKind::Jpg));
        assert_eq!(file_kind(Path::new("a.jpeg")), Some(FileKind::Jpg));
        assert_eq!(file_kind(Path::new("a.png")), Some(FileKind::Png));
        assert_eq!(file_kind(Path::new("a.bmp")), Some(FileKind::Bmp));
        assert_eq!(file_kind(Path::new("a.md")), Some(FileKind::Md));
        assert_eq!(file_kind(Path::new("a.markdown")), Some(FileKind::Md));
        assert_eq!(file_kind(Path::new("a.docx")), Some(FileKind::Docx));
        assert_eq!(file_kind(Path::new("a.DOCX")), Some(FileKind::Docx));
        assert_eq!(file_kind(Path::new("a.txt")), None);
        assert_eq!(file_kind(Path::new("noext")), None);
    }

    #[test]
    fn resolve_path_joins_relative_paths() {
        // Self-contained: the target file is created in a fresh temp
        // directory instead of depending on a repository file (PLAN.md).
        // Самодостаточный: целевой файл создаётся в новом временном
        // каталоге вместо зависимости от файла репозитория (PLAN.md).
        let dir = std::env::temp_dir().join(format!("dw_files_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("PLAN.md"), b"x").unwrap();
        let p = resolve_path(&dir, "PLAN.md").unwrap();
        assert!(p.is_file());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resolve_path_rejects_traversal_outside_root() {
        let root = std::env::current_dir().unwrap();
        let outside = root.parent().expect("test CWD has a parent").join("..");
        let r = resolve_path(&root, outside.to_str().unwrap());
        assert!(r.is_err());
        match r.unwrap_err() {
            ApiError { status, .. } => {
                assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
            }
        }
    }

    #[test]
    fn resolve_path_empty_input_is_bad_request() {
        let root = std::env::current_dir().unwrap();
        let e = resolve_path(&root, "   ").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn resolve_path_missing_root_is_not_found() {
        let missing = std::env::temp_dir().join("definitely-missing-root-12345");
        let e = resolve_path(&missing, "x.png").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn resolve_path_missing_file_is_not_found() {
        let root = std::env::current_dir().unwrap();
        let e = resolve_path(&root, "no-such-file-xyz.png").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn resolve_path_rejects_absolute_path_outside_root() {
        let root = std::env::current_dir().unwrap();
        // An absolute path outside the root: Path::join keeps the absolute
        // path, canonicalize succeeds, but the path does not start with the root.
        // Абсолютный путь вне корня: canonicalize успешен, но путь не начинается с корня.
        let dir = std::env::temp_dir().join("docworks-escape-test");
        std::fs::create_dir_all(&dir).unwrap();
        let outside = dir.join("outside.png");
        std::fs::write(&outside, b"X").unwrap();

        let r = resolve_path(&root, outside.to_str().unwrap()).unwrap_err();
        assert_eq!(r.status, axum::http::StatusCode::BAD_REQUEST);
        let msg = r.to_string();
        assert!(
            msg.contains("escapes the allowed root"),
            "message was: {msg}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_file_checks_kind_and_readability() {
        let dir = std::env::temp_dir().join("docworks-files-test");
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("ok.png");
        std::fs::write(&png, b"PNGDATA").unwrap();

        // correct kind — ok
        // правильный вид — ok
        assert_eq!(read_file(&png, FileKind::Png).unwrap(), b"PNGDATA");

        // wrong kind — 415
        // неверный вид — 415
        let e = read_file(&png, FileKind::Pdf).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);

        // no extension — kind check passes, read succeeds
        // без расширения — проверка вида проходит, чтение успешно
        let bare = dir.join("bare");
        std::fs::write(&bare, b"X").unwrap();
        assert_eq!(read_file(&bare, FileKind::Png).unwrap(), b"X");

        // missing file — 404
        // несуществующий файл — 404
        let missing = dir.join("missing.png");
        let e = read_file(&missing, FileKind::Png).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::NOT_FOUND);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(windows)]
    #[test]
    fn read_file_surfaces_io_errors_as_internal() {
        // Open the file without share flags so any concurrent read requiring
        // sharing is denied by the OS — this deterministically causes an error
        // in `std::fs::read` inside `read_file`.
        // Открываем файл без флагов разделения, чтобы одновременное чтение
        // отклонялось ОС — детерминированная ошибка в `std::fs::read`.
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join("docworks-read-err");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("locked.png");
        std::fs::write(&p, b"DATA").unwrap();

        let _locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0) // FILE_SHARE_NONE
            .open(&p)
            .unwrap();

        let e = read_file(&p, FileKind::Png).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        drop(_locked);
        std::fs::remove_dir_all(&dir).ok();
    }
}
