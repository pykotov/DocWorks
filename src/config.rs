use std::path::PathBuf;

/// Runtime configuration for the DocWorks HTTP service.
///
/// Конфигурация в рантайме для HTTP-сервиса DocWorks.
#[derive(Debug, Clone)]
pub struct Config {
    /// TCP port the HTTP server binds to.
    ///
    /// TCP-порт, к которому привязывается HTTP-сервер.
    pub port: u16,
    /// Root directory used as the base for resolving file paths.
    ///
    /// Корневой каталог, относительно которого разрешаются файловые пути.
    pub file_root: PathBuf,
    /// Directory with TTF fonts used by the markdown → PDF engine.
    ///
    /// Каталог с TTF-шрифтами, которые использует движок markdown → PDF.
    pub fonts_dir: PathBuf,
    /// Directory with det.rten, rec.mnn and dict.txt model files.
    ///
    /// Каталог с файлами det.rten, rec.mnn и dict.txt.
    pub ocr_models_dir: PathBuf,
    /// Number of OCR engines in the pool (`0` — OCR disabled).
    ///
    /// Количество движков OCR в пуле (`0` — OCR отключён).
    pub ocr_pool_size: usize,
    /// Maximum number of PDF pages per request.
    ///
    /// Максимальное число страниц PDF на один запрос.
    pub max_pages: usize,
    /// Default PDF rasterisation scale (1.0 ≈ 72 dpi).
    ///
    /// Масштаб растеризации PDF по умолчанию (1.0 ≈ 72 dpi).
    pub pdf_render_scale: f32,
    /// API key (env `DOCWORKS_API_KEY`). `None` — authentication disabled.
    ///
    /// API-ключ (env `DOCWORKS_API_KEY`). `None` — аутентификация отключена.
    pub api_key: Option<String>,
    /// Env `DOCWORKS_ALLOW_PUBLIC_BIND`. If `true`, the service may bind to
    /// all interfaces even without an API key. Defaults to `false`.
    ///
    /// Env `DOCWORKS_ALLOW_PUBLIC_BIND`. Если `true`, сервис может привязаться
    /// ко всем интерфейсам даже без API-ключа. По умолчанию `false`.
    pub allow_public_bind: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: 12549,
            file_root: PathBuf::from("."),
            fonts_dir: PathBuf::from("fonts"),
            ocr_models_dir: PathBuf::from("models"),
            ocr_pool_size: 4,
            max_pages: 30,
            pdf_render_scale: 2.0,
            api_key: None,
            allow_public_bind: false,
        }
    }
}

impl Config {
    /// Build a [`Config`] from `KEY=value` pairs (e.g. `std::env::vars()`).
    ///
    /// Собирает [`Config`] из пар `KEY=value` (например, `std::env::vars()`).
    pub fn from_env() -> Self {
        let mut m = std::collections::HashMap::new();
        for (k, v) in std::env::vars() {
            m.insert(k, v);
        }
        Self::parse(
            m.get("DOCWORKS_PORT").map(String::as_str),
            m.get("DOCWORKS_FILE_ROOT").map(String::as_str),
            m.get("DOCWORKS_FONTS_DIR").map(String::as_str),
            m.get("DOCWORKS_OCR_MODELS_DIR").map(String::as_str),
            m.get("DOCWORKS_OCR_POOL_SIZE").map(String::as_str),
            m.get("DOCWORKS_MAX_PAGES").map(String::as_str),
            m.get("DOCWORKS_PDF_RENDER_SCALE").map(String::as_str),
            m.get("DOCWORKS_API_KEY").map(String::as_str),
            m.get("DOCWORKS_ALLOW_PUBLIC_BIND").map(String::as_str),
        )
    }

    /// Pure entry point for parsing: each branch is testable without
    /// touching the process environment.
    ///
    /// Чистая точка входа для разбора: каждая ветка тестируема без
    /// обращения к env процесса.
    fn parse(
        port: Option<&str>,
        file_root: Option<&str>,
        fonts_dir: Option<&str>,
        ocr_models_dir: Option<&str>,
        ocr_pool_size: Option<&str>,
        max_pages: Option<&str>,
        pdf_render_scale: Option<&str>,
        api_key: Option<&str>,
        allow_public_bind: Option<&str>,
    ) -> Self {
        let d = Config::default();
        Self {
            port: port
                .and_then(parse_u16)
                .unwrap_or(d.port),
            file_root: file_root.map(PathBuf::from).unwrap_or(d.file_root),
            fonts_dir: fonts_dir.map(PathBuf::from).unwrap_or(d.fonts_dir),
            ocr_models_dir: ocr_models_dir.map(PathBuf::from).unwrap_or(d.ocr_models_dir),
            // 0 is a valid value: it fully disables the OCR pool.
            // 0 — корректное значение: оно полностью отключает пул OCR.
            ocr_pool_size: ocr_pool_size.and_then(parse_usize).unwrap_or(d.ocr_pool_size),
            max_pages: max_pages
                .and_then(parse_usize)
                .filter(|v| *v > 0)
                .unwrap_or(d.max_pages),
            pdf_render_scale: pdf_render_scale
                .and_then(parse_positive_f32)
                .unwrap_or(d.pdf_render_scale),
            api_key: api_key
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string),
            allow_public_bind: allow_public_bind.map(parse_bool).unwrap_or(false),
        }
    }
}

/// Resolve the effective `file_root` path.
///
/// If `explicit` is `Some`, it is used as-is. Otherwise a sensible default
/// is chosen based on the run mode:
/// - console: `<dir(exe)>/DocWorksTemp`
/// - service: `%APPDATA%/DocWorksTemp` (falls back to `%USERPROFILE%/AppData/Roaming/DocWorksTemp`)
///
/// Разрешает эффективный путь `file_root`.
///
/// Если `explicit` задан — используется как есть. Иначе выбирается
/// дефолтный путь в зависимости от режима запуска:
/// - консоль: `<dir(exe)>/DocWorksTemp`
/// - служба: `%APPDATA%/DocWorksTemp` (фолбэк `%USERPROFILE%/AppData/Roaming/DocWorksTemp`)
pub fn resolve_file_root(explicit: Option<&str>, is_service: bool) -> PathBuf {
    if let Some(p) = explicit {
        return PathBuf::from(p);
    }
    if is_service {
        // Service mode: CWD = System32, use %APPDATA% or %USERPROFILE%.
        // Служебный режим: CWD = System32, используем %APPDATA% или %USERPROFILE%.
        if let Some(appdata) = std::env::var("APPDATA").ok().filter(|v| !v.is_empty()) {
            return PathBuf::from(appdata).join("DocWorksTemp");
        }
        if let Some(profile) = std::env::var("USERPROFILE").ok().filter(|v| !v.is_empty()) {
            return PathBuf::from(profile).join("AppData").join("Roaming").join("DocWorksTemp");
        }
    }
    // Console mode: next to the executable (or a CWD-relative fallback).
    // Консольный режим: рядом с исполняемым файлом (либо фолбэк относительно CWD).
    console_file_root(std::env::current_exe().ok())
}

/// Console-mode default: `<dir(exe)>/DocWorksTemp`; when the executable
/// path is unavailable (or has no parent) it falls back to `./DocWorksTemp`.
///
/// Дефолт консольного режима: `<dir(exe)>/DocWorksTemp`; при недоступном
/// пути к exe (или отсутствии parent) — фолбэк `./DocWorksTemp`.
fn console_file_root(exe: Option<PathBuf>) -> PathBuf {
    match exe.and_then(|p| p.parent().map(PathBuf::from)) {
        Some(dir) => dir.join("DocWorksTemp"),
        None => PathBuf::from(".").join("DocWorksTemp"),
    }
}

fn parse_u16(s: &str) -> Option<u16> {
    s.trim().parse().ok()
}

fn parse_usize(s: &str) -> Option<usize> {
    s.trim().parse().ok()
}

fn parse_positive_f32(s: &str) -> Option<f32> {
    s.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

/// Parse a boolean env var: `1|true|yes|on` (case-insensitive) → `true`,
/// everything else (including empty/unset) → `false`.
///
/// Разбор булевых env-переменных: `1|true|yes|on` (без учёта регистра)
/// дают `true`, всё остальное (включая пустое/незаданное) — `false`.
fn parse_bool(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(
        port: Option<&str>,
        file_root: Option<&str>,
        fonts_dir: Option<&str>,
        ocr_models_dir: Option<&str>,
        ocr_pool_size: Option<&str>,
        max_pages: Option<&str>,
        pdf_render_scale: Option<&str>,
        api_key: Option<&str>,
        allow_public_bind: Option<&str>,
    ) -> Config {
        Config::parse(
            port,
            file_root,
            fonts_dir,
            ocr_models_dir,
            ocr_pool_size,
            max_pages,
            pdf_render_scale,
            api_key,
            allow_public_bind,
        )
    }

    #[test]
    fn defaults_when_nothing_provided() {
        let c = Config::default();
        assert_eq!(c.port, 12549);
        assert_eq!(c.file_root, PathBuf::from("."));
        assert_eq!(c.fonts_dir, PathBuf::from("fonts"));
        assert_eq!(c.ocr_models_dir, PathBuf::from("models"));
        assert_eq!(c.ocr_pool_size, 4);
        assert_eq!(c.max_pages, 30);
        assert!((c.pdf_render_scale - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn parses_valid_values() {
        let c = all(
            Some("9999"),
            Some("/srv/files"),
            Some("myfonts"),
            Some("mymodels"),
            Some("2"),
            Some("5"),
            Some("3.5"),
            Some(" key-1 "),
            Some("1"),
        );
        assert_eq!(c.port, 9999);
        assert_eq!(c.file_root, PathBuf::from("/srv/files"));
        assert_eq!(c.fonts_dir, PathBuf::from("myfonts"));
        assert_eq!(c.ocr_models_dir, PathBuf::from("mymodels"));
        assert_eq!(c.ocr_pool_size, 2);
        assert_eq!(c.max_pages, 5);
        assert_eq!(c.pdf_render_scale, 3.5);
        assert_eq!(c.api_key.as_deref(), Some("key-1"));
        assert!(c.allow_public_bind);
    }

    #[test]
    fn api_key_blank_becomes_none() {
        let c = all(None, None, None, None, None, None, None, Some("   "), None);
        assert_eq!(c.api_key, None);
    }

    #[test]
    fn allow_public_bind_truthy_and_falsy() {
        for v in ["1", "true", "TRUE", "yes", "on", " 1 "] {
            let c = all(None, None, None, None, None, None, None, None, Some(v));
            assert!(c.allow_public_bind, "value={v}");
        }
        for v in ["0", "false", "no", "off", "2", "x", ""] {
            let c = all(None, None, None, None, None, None, None, None, Some(v));
            assert!(!c.allow_public_bind, "value={v}");
        }
        let c = all(None, None, None, None, None, None, None, None, None);
        assert!(!c.allow_public_bind);
    }

    #[test]
    fn invalid_values_fall_back_to_defaults() {
        let d = Config::default();
        let c = all(
            Some("not_a_port"),
            None,
            None,
            None,
            Some("abc"),
            Some("-4"),
            Some("nan"),
            None,
            None,
        );
        assert_eq!(c.port, d.port);
        assert_eq!(c.file_root, d.file_root);
        assert_eq!(c.ocr_pool_size, d.ocr_pool_size);
        assert_eq!(c.max_pages, d.max_pages);
        assert_eq!(c.pdf_render_scale, d.pdf_render_scale);
    }

    #[test]
    fn zero_or_negative_counts_fall_back_to_defaults() {
        let d = Config::default();
        let c = all(None, None, None, None, Some("0"), Some("0"), Some("0.0"), None, None);
        // DOCWORKS_OCR_POOL_SIZE=0 is a valid state (OCR disabled) — no fallback.
        // DOCWORKS_OCR_POOL_SIZE=0 — корректное состояние (OCR отключён) — без отката.
        assert_eq!(c.ocr_pool_size, 0);
        assert_eq!(c.max_pages, d.max_pages);
        assert_eq!(c.pdf_render_scale, d.pdf_render_scale);
    }

    #[test]
    fn whitespace_is_trimmed() {
        let c = all(Some(" 8081 "), None, None, None, None, None, None, None, None);
        assert_eq!(c.port, 8081);
    }

    #[test]
    fn from_env_uses_process_environment() {
        // Values set by the test runtime (or inherited) must not panic.
        // Значения, заданные тестовым рантаймом (или унаследованные), не должны вызывать панику.
        let _ = Config::from_env();
    }

    #[test]
    fn resolve_file_root_explicit_wins() {
        let p = resolve_file_root(Some("/custom/path"), false);
        assert_eq!(p, PathBuf::from("/custom/path"));
        let p = resolve_file_root(Some("/custom/path"), true);
        assert_eq!(p, PathBuf::from("/custom/path"));
    }

    // Serializes tests that read or mutate the process environment
    // (set_var/remove_var are unsafe on edition 2024, the env is global).
    // Сериализует тесты, читающие или меняющие окружение процесса
    // (set_var/remove_var — unsafe в edition 2024, окружение глобально).
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// RAII guard that overrides `APPDATA`/`USERPROFILE` for the duration of
    /// a test and restores the previous values on drop (even if the test
    /// panics), so these tests never leak into the process environment.
    /// Create it while holding `ENV_LOCK`.
    ///
    /// RAII-страж: переопределяет `APPDATA`/`USERPROFILE` на время теста и
    /// восстанавливает прежние значения при выходе (в том числе при панике),
    /// чтобы тесты не просачивали их в окружение процесса.
    /// Создавать, держа `ENV_LOCK`.
    struct AppdataGuard {
        appdata: Option<std::ffi::OsString>,
        userprofile: Option<std::ffi::OsString>,
    }

    impl AppdataGuard {
        fn set(appdata: &std::ffi::OsStr, userprofile: &std::ffi::OsStr) -> Self {
            let prev = Self {
                appdata: std::env::var_os("APPDATA"),
                userprofile: std::env::var_os("USERPROFILE"),
            };
            unsafe {
                std::env::set_var("APPDATA", appdata);
                std::env::set_var("USERPROFILE", userprofile);
            }
            prev
        }
    }

    impl Drop for AppdataGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.appdata {
                    Some(v) => std::env::set_var("APPDATA", v),
                    None => std::env::remove_var("APPDATA"),
                }
                match &self.userprofile {
                    Some(v) => std::env::set_var("USERPROFILE", v),
                    None => std::env::remove_var("USERPROFILE"),
                }
            }
        }
    }

    /// Restores `APPDATA`/`USERPROFILE` to whatever they were before the
    /// test (or removes them, if they were unset) — used by tests that must
    /// not leak environment changes into the rest of the process.
    /// Возвращает `APPDATA`/`USERPROFILE` в состояние до теста (или удаляет,
    /// если не были заданы) — для тестов, не оставляющих следов в окружении.
    fn restore_env(appdata: Option<std::ffi::OsString>, userprofile: Option<std::ffi::OsString>) {
        unsafe {
            match appdata {
                Some(v) => std::env::set_var("APPDATA", v),
                None => std::env::remove_var("APPDATA"),
            }
            match userprofile {
                Some(v) => std::env::set_var("USERPROFILE", v),
                None => std::env::remove_var("USERPROFILE"),
            }
        }
    }

    #[test]
    fn appdata_guard_drop_removes_unset_vars() {
        let _env = ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let prev_appdata = std::env::var_os("APPDATA");
        let prev_profile = std::env::var_os("USERPROFILE");
        unsafe {
            std::env::remove_var("APPDATA");
            std::env::remove_var("USERPROFILE");
        }
        // The guard has nothing to restore: on drop it must remove the
        // variables instead of restoring previous values.
        // Стражу нечего восстанавливать: при выходе он должен удалить
        // переменные, а не возвращать прежние значения.
        let guard = AppdataGuard {
            appdata: None,
            userprofile: None,
        };
        std::mem::drop(guard);
        assert!(std::env::var_os("APPDATA").is_none());
        assert!(std::env::var_os("USERPROFILE").is_none());
        // Do not leak the removal into the process environment.
        // Не оставляем удаления в окружении процесса.
        restore_env(prev_appdata, prev_profile);
    }

    #[test]
    fn restore_env_none_arms_remove_the_variables() {
        let _env = ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let prev_appdata = std::env::var_os("APPDATA");
        let prev_profile = std::env::var_os("USERPROFILE");
        // The `None` arms: the helper must remove the variables instead of
        // setting them.
        // Ветка `None`: помощник должен удалить переменные, а не записать их.
        restore_env(None, None);
        assert!(std::env::var_os("APPDATA").is_none());
        assert!(std::env::var_os("USERPROFILE").is_none());
        // Put the environment back the way it was.
        // Возвращаем окружение в прежнее состояние.
        restore_env(prev_appdata, prev_profile);
    }

    #[test]
    fn appdata_guard_drop_restores_previous_values() {
        let _env = ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let prev_appdata = std::env::var_os("APPDATA");
        let prev_profile = std::env::var_os("USERPROFILE");
        // Set up the "current" environment, as AppdataGuard::set() would.
        // Устанавливаем «текущее» окружение, как это сделала бы AppdataGuard::set().
        unsafe {
            std::env::set_var("APPDATA", "dw-new-appdata");
            std::env::set_var("USERPROFILE", "dw-new-profile");
        }
        // A guard that captured previous values must restore exactly those
        // on drop (the `Some` arms) — not remove them.
        // Стража с запомненными прежними значениями при выходе восстанавливает
        // именно их (ветки `Some`), а не удаляет переменные.
        let guard = AppdataGuard {
            appdata: Some(std::ffi::OsString::from("dw-orig-appdata")),
            userprofile: Some(std::ffi::OsString::from("dw-orig-profile")),
        };
        std::mem::drop(guard);
        assert_eq!(
            std::env::var_os("APPDATA"),
            Some(std::ffi::OsString::from("dw-orig-appdata"))
        );
        assert_eq!(
            std::env::var_os("USERPROFILE"),
            Some(std::ffi::OsString::from("dw-orig-profile"))
        );
        restore_env(prev_appdata, prev_profile);
    }

    #[test]
    fn resolve_file_root_default_ends_with_docworkstemp() {
        let _env = ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let p = resolve_file_root(None, false);
        assert_eq!(p.file_name(), Some(std::ffi::OsStr::new("DocWorksTemp")));
        let p = resolve_file_root(None, true);
        assert_eq!(p.file_name(), Some(std::ffi::OsStr::new("DocWorksTemp")));
    }

    #[test]
    fn resolve_file_root_service_uses_appdata() {
        let _env = ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let appdata = std::env::temp_dir().join("dw-test-appdata");
        // A set (non-empty) APPDATA wins in service mode.
        // Заполненный APPDATA побеждает в режиме службы.
        let _guard = AppdataGuard::set(appdata.as_os_str(), std::ffi::OsStr::new(""));
        let p = resolve_file_root(None, true);
        assert_eq!(p, appdata.join("DocWorksTemp"));
    }

    #[test]
    fn resolve_file_root_service_uses_userprofile_fallback() {
        let _env = ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let profile = std::env::temp_dir().join("dw-test-profile");
        // An empty APPDATA is treated as unset → the USERPROFILE branch.
        // Пустое APPDATA считается незаданным → срабатывает USERPROFILE-ветка.
        let _guard = AppdataGuard::set(std::ffi::OsStr::new(""), profile.as_os_str());
        let p = resolve_file_root(None, true);
        assert_eq!(
            p,
            profile.join("AppData").join("Roaming").join("DocWorksTemp")
        );
    }

    #[test]
    fn resolve_file_root_service_falls_back_to_console_without_env() {
        let _env = ENV_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // Both APPDATA and USERPROFILE empty/unset → the console fallback
        // (next to the executable) is used even in service mode.
        // APPDATA и USERPROFILE пусты/не заданы → даже в режиме службы
        // действует консольный фолбэк (рядом с исполняемым файлом).
        let _guard = AppdataGuard::set(std::ffi::OsStr::new(""), std::ffi::OsStr::new(""));
        let p = resolve_file_root(None, true);
        assert_eq!(p.file_name(), Some(std::ffi::OsStr::new("DocWorksTemp")));
    }

    #[test]
    fn console_file_root_uses_exe_dir_or_cwd_fallback() {
        // A normal executable path: the parent directory wins.
        // Обычный путь к exe: побеждает родительский каталог.
        assert_eq!(
            console_file_root(Some(PathBuf::from("/opt/bin/docworks.exe"))),
            PathBuf::from("/opt/bin/DocWorksTemp")
        );
        // A parent-less path (the filesystem root) and a missing path
        // both hit the CWD fallback.
        // Путь без parent'а (корень ФС) и отсутствующий путь — CWD-фолбэк.
        assert_eq!(
            console_file_root(Some(PathBuf::from("/"))),
            PathBuf::from("./DocWorksTemp")
        );
        assert_eq!(console_file_root(None), PathBuf::from("./DocWorksTemp"));
    }
}
