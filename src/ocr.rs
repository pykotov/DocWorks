use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusto::engine::RustO;
use rusto::{DetConfig, GlobalConfig, InitializeConfig, RecConfig};

use crate::error::ApiError;

/// Global serialisation of rusto runtime work (test builds only).
///
/// The rusto/rten runtime does not tolerate concurrent initialisation or
/// recognition from multiple threads: parallel test threads, each of which
/// initialises engines (or runs inference), stall with no CPU progress. In a
/// test build every entry point that touches the runtime — [`OcrPool::new`]
/// and [`recognize`] — first acquires this lock, which makes runs
/// deterministic for any `--test-threads` value.
///
/// Глобальная сериализация работы с рантаймом rusto (только тестовые сборки).
///
/// Движок rusto/rten не терпит одновременной инициализации или распознавания
/// с нескольких потоков: параллельные тестовые потоки, каждый из которых
/// инициализирует движки (или запускает инференс), тупят без какого-либо
/// прогресса по CPU. В тестовой сборке каждая точка входа, касающаяся
/// рантайма — [`OcrPool::new`] и [`recognize`] — сначала захватывает эту
/// блокировку, что делает прогон детерминированным при любом значении
/// `--test-threads`.
#[cfg(test)]
static OCR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `true` once the optional NVIDIA CUDA GEMM backend has been registered
/// for recognition (only possible in builds with the `gpu` feature and an
/// installed driver); stays `false` in default builds and when the driver
/// is missing.
///
/// `true`, когда опциональный NVIDIA CUDA GEMM-бэкенд успешно зарегистрирован
/// для распознавания (возможно только в сборках с фичей `gpu` и установленным
/// драйвером); в обычных сборках и без драйвера остаётся `false`.
static GPU_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Maps the backend flag to its reported label. Pure, so both outcomes are
/// unit-testable without touching the process-global flag.
///
/// Отображение флага бэкенда на отчитываемую метку. Чистая функция, поэтому
/// оба исхода юнит-тестируются без изменения процесс-глобального флага.
fn backend_label(gpu_active: bool) -> &'static str {
    if gpu_active {
        "GPU"
    } else {
        "CPU"
    }
}

/// The OCR recognition backend label for reporting: `"GPU"` when the CUDA
/// backend is registered, otherwise `"CPU"`.
///
/// Метка бэкенда OCR-распознавания для отчётов: `"GPU"`, когда зарегистрирован
/// CUDA-бэкенд, иначе `"CPU"`.
pub fn ocr_backend_label() -> &'static str {
    use std::sync::atomic::Ordering;
    backend_label(GPU_ACTIVE.load(Ordering::Relaxed))
}

/// Pool of `RustO` engine instances.
///
/// `RustO` requires exclusive borrowing for inference, so every concurrent
/// OCR job takes an engine out of the pool and returns it on completion
/// (RAII, panic-safe).
///
/// Пул экземпляров движка `RustO`.
///
/// `RustO` требует исключительного заимствования для инференса, поэтому каждый
/// конкурентный OCR-заказ забирает движок из пула и возвращает его по
/// завершении (RAII, устойчиво к паникам).
pub struct OcrPool {
    engines: Mutex<Vec<RustO>>,
    size: usize,
}

/// RAII wrapper: returns the engine to the pool on drop.
///
/// RAII-обёртка: возвращает движок в пул при drop.
pub struct OcrEngine<'a> {
    pool: &'a OcrPool,
    engine: Option<RustO>,
}

impl std::fmt::Debug for OcrEngine<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OcrEngine")
            .field("engine", &self.engine.is_some())
            .finish()
    }
}

impl Drop for OcrEngine<'_> {
    fn drop(&mut self) {
        self.engine
            .take()
            .map(|engine| {
                let mut engines = self.pool.engines.lock().expect("OCR pool mutex is poisoned");
                engines.push(engine);
            });
    }
}

impl<'a> OcrEngine<'a> {
    /// Mutable borrow of the engine for the recognition call.
    ///
    /// Мутабельное заимствование движка для вызова распознавания.
    pub fn engine(&mut self) -> &mut RustO {
        self.engine.as_mut().expect("engine has already been taken")
    }
}

/// Checks that all three model files are present in a directory.
///
/// Проверка наличия всех трёх файлов моделей в каталоге.
fn has_models(p: &Path) -> bool {
    p.join("det.rten").is_file()
        && p.join("rec.mnn").is_file()
        && p.join("dict.txt").is_file()
}

/// Resolve the directory that actually holds the OCR models.
///
/// `dir` may be absolute or relative; in the latter case we first try it as
/// is (relative to CWD), then relative to `exe_dir` — so the service works
/// no matter where the binary was launched from.
///
/// Разрешение каталога, в котором на самом деле лежат модели OCR.
///
/// `dir` может быть абсолютным или относительным; в последнем случае сначала
/// пробуем как есть (относительно CWD), затем относительно `exe_dir` — так
/// сервис работает, откуда бы бинарник ни был запущен.
pub fn resolve_models_dir_in(dir: &Path, exe_dir: Option<&Path>) -> Result<PathBuf, ApiError> {
    let base = PathBuf::from(dir);
    let candidates: Vec<PathBuf> = if base.is_absolute() {
        vec![base.clone()]
    } else {
        let mut v = vec![base.clone()];
        if let Some(ed) = exe_dir {
            v.push(ed.join(&base));
        }
        v
    };

    for c in &candidates {
        if has_models(c) {
            return Ok(c.clone());
        }
    }

    let mut looked = format!(
        "модели OCR не найдены в '{}' (ожидались det.rten, rec.mnn, dict.txt) / OCR models not found in '{}' (expected det.rten, rec.mnn, dict.txt)",
        base.display(),
        base.display()
    );
    if let Some(ed) = exe_dir {
        looked.push_str(&format!(" или '{}'", ed.join(&base).display()));
    }
    Err(ApiError::not_found(looked))
}

/// The directory of the current executable, if it can be determined.
///
/// Каталог текущего исполняемого файла, если удаётся определить.
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from))
}

/// Resolve the models directory via CWD and the executable's directory.
///
/// Разрешение каталога моделей через CWD и каталог исполняемого файла.
pub fn resolve_models_dir(dir: &str) -> Result<PathBuf, ApiError> {
    resolve_models_dir_in(Path::new(dir), exe_dir().as_deref())
}

/// Build an `InitializeConfig` that loads the three local model files
/// (detection `.rten`, recognition `.mnn`, dictionary `.txt`) with the
/// PP-OCRv6 recognition preset. No network and no auto-download.
///
/// Сборка `InitializeConfig`, загружающая три локальных файла моделей
/// (детекция `.rten`, распознавание `.mnn`, словарь `.txt`) с пресетом
/// распознавания PP-OCRv6. Без сети и без авто-загрузки.
fn build_initialize_config(models_dir: &Path) -> Result<InitializeConfig, ApiError> {
    let det_path = models_dir.join("det.rten");
    let rec_path = models_dir.join("rec.mnn");
    let dict_path = models_dir.join("dict.txt");

    for p in [&det_path, &rec_path, &dict_path] {
        if !p.is_file() {
            return Err(ApiError::internal(format!(
                "файл модели OCR отсутствует: {} / OCR model file is missing: {}",
                p.display(),
                p.display()
            )));
        }
    }

    let mut rec = RecConfig::ppv6(rec_path, Some(dict_path));
    // The PP-OCRv6 medium recognition model is trained on 640-px-wide input
    // (the preset ships 320); at that width it emits 80 timesteps, matching the
    // model output width of 852 (1 blank + 850 dict chars + 1 space).
    rec.rec_img_shape = [3, 48, 640];

    Ok(InitializeConfig {
        det: DetConfig::ppv5(det_path),
        rec,
        global: GlobalConfig::default(),
        ..Default::default()
    })
}

/// Register the optional NVIDIA CUDA GEMM backend for the recognition engine
/// (compiled in only when the `gpu` cargo feature is enabled).
///
/// Idempotent: the CUDA context is allocated exactly once per process, even
/// though [`OcrPool::new`] runs again in tests. Without an NVIDIA driver
/// `init_and_register()` returns `Err`, in which case recognition simply runs
/// on CPU (the rusto-nn global backend registry stays empty). On success it
/// sets `GPU_ACTIVE`, so [`ocr_backend_label`] reports `"GPU"`.
///
/// Регистрация опционального CUDA GEMM-бэкенда для движка распознавания
/// (компилируется только при включённой cargo-фиче `gpu`). Идемпотентна:
/// CUDA-контекст выделяется один раз на процесс, даже при повторном запуске
/// [`OcrPool::new`] в тестах. Без драйвера NVIDIA `init_and_register()`
/// вернёт `Err`, тогда распознавание просто идёт на CPU (глобальный реестр
/// бэкендов rusto-nn остаётся пустым). При успехе устанавливает `GPU_ACTIVE`,
/// чтобы [`ocr_backend_label`] отчитывался `"GPU"`.
#[cfg(feature = "gpu")]
fn cuda_init() {
    use std::sync::atomic::Ordering;
    use std::sync::Once;
    static CUDA_INIT: Once = Once::new();
    CUDA_INIT.call_once(|| match rusto_nn_cuda::init_and_register() {
        Ok(()) => {
            GPU_ACTIVE.store(true, Ordering::Relaxed);
            tracing::info!("NVIDIA CUDA GEMM backend registered for recognition (GPU acceleration active)");
        }
        Err(e) => tracing::warn!("CUDA driver unavailable, recognition runs on CPU: {e}"),
    });
}

impl OcrPool {
    /// Initialise the pool from `size` rusto engines on local models in `models_dir`.
    ///
    /// The directory must contain `det.rten` (PP-OCRv5 mobile detection),
    /// `rec.mnn` (PP-OCRv6 medium recognition, Cyrillic) and `dict.txt`
    /// (Cyrillic dictionary). When built with the `gpu` feature an NVIDIA CUDA
    /// GEMM backend is registered for the recognition engine; without a driver
    /// it transparently falls back to CPU.
    ///
    /// Инициализация пула из `size` движков rusto по локальным моделям в `models_dir`.
    ///
    /// Каталог должен содержать `det.rten` (детекция PP-OCRv5 mobile),
    /// `rec.mnn` (распознавание PP-OCRv6 medium, кириллица) и `dict.txt`
    /// (кириллический словарь). При сборке с фичей `gpu` для движка
    /// распознавания регистрируется CUDA GEMM-бэкенд; без драйвера выполняется
    /// прозрачный откат на CPU.
    pub fn new(models_dir: &Path, size: usize) -> Result<Self, ApiError> {
        // In a test build we serialise rusto runtime work (initialisation
        // + engine construction) between threads — see `OCR_LOCK`.
        // В тестовой сборке сериализуем работу с рантаймом rusto (инициализация
        // + сборка движков) между потоками — см. `OCR_LOCK`.
        #[cfg(test)]
        let _ocr_serial = OCR_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        rusto::init();

        // Optional NVIDIA CUDA acceleration (compiled in only with the `gpu`
        // feature); degrades to CPU when no driver is present.
        // Опциональное ускорение NVIDIA CUDA (компилируется только при фиче
        // `gpu`); без драйвера выполняется откат на CPU.
        #[cfg(feature = "gpu")]
        cuda_init();

        let config = build_initialize_config(models_dir)?;

        let mut engines = Vec::with_capacity(size);
        for i in 0..size {
            let engine = RustO::initialize(config.clone())
                .map_err(|e| ApiError::internal(format!("не удалось инициализировать движок rusto #{i}: {e} / failed to initialize rusto engine #{i}: {e}")))?;
            engines.push(engine);
        }

        Ok(Self {
            engines: Mutex::new(engines),
            size,
        })
    }

    /// Take an engine out of the pool; it goes back on drop of the wrapper.
    ///
    /// Забрать движок из пула; вернётся в пул при drop обёртки.
    pub fn acquire(&self) -> Result<OcrEngine<'_>, ApiError> {
        let mut engines = self
            .engines
            .lock()
            .map_err(|_| ApiError::internal("пул OCR отравлен / OCR pool is poisoned"))?;
        engines
            .pop()
            .map(|engine| OcrEngine {
                pool: self,
                engine: Some(engine),
            })
            .ok_or_else(|| ApiError::unavailable("пул OCR исчерпан (все движки заняты) / OCR pool exhausted (all engines busy)"))
    }

    /// Number of engines in the pool (busy and free).
    ///
    /// Число движков в пуле (занятые и свободные).
    pub fn len(&self) -> usize {
        self.size
    }

    /// Test-only: poison the engines mutex by panicking while holding the lock.
    /// Call via `std::panic::catch_unwind` and expect the panic.
    ///
    /// Только для тестов: отравить mutex движков, упасть в панике, удерживая
    /// блокировку. Вызывать через `std::panic::catch_unwind` и ожидать панику.
    #[cfg(test)]
    pub fn poison_for_tests(&self) {
        let _guard = self
            .engines
            .lock()
            .expect("pool is not poisoned yet");
        panic!("poisoning the OCR pool for tests");
    }
}

/// Recognise (OCR) an encoded image (PNG/JPEG bytes):
/// text lines are joined into a single string.
///
/// Распознавание (OCR) закодированного изображения (байты PNG/JPEG):
/// строки текста склеиваются в одну строку.
pub fn recognize(pool: &OcrPool, image_bytes: &[u8]) -> Result<String, ApiError> {
    // In a test build we serialise inference across all pools and threads —
    // see `OCR_LOCK`. In production, in-pool parallelism is preserved.
    // В тестовой сборке сериализуем инференс во всех пулах и потоках — см.
    // `OCR_LOCK`. В проде сохраняется параллелизм внутри пула.
    #[cfg(test)]
    let _ocr_serial = OCR_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    let mut guard = pool.acquire()?;
    let source = rusto::ImageSource::Bytes(image_bytes.to_vec());
    let result = rusto::DetectTextBuilder::new(guard.engine(), source)
    	.with_auto_unwarp(true)
    	.with_layout_reading(true)
        .as_lines()
        .run()
        .map_err(|e| ApiError::internal(format!("сбой распознавания OCR: {e} / OCR recognition failed: {e}")))?;

    Ok(collect_text(result))
}

/// Flatten a rusto `DetectTextResult` into plain text: structured lines are
/// trimmed, empties are dropped and joined by newlines; a spatial result is
/// returned as is.
///
/// Разворот `DetectTextResult` rusto в простой текст: структурированные строки
/// ужимаются, пустые выбрасываются и склеиваются переводами строк;
/// пространственный результат возвращается как есть.
pub fn collect_text(result: rusto::DetectTextResult) -> String {
    match result {
        rusto::DetectTextResult::Structured(items) => items
            .iter()
            .map(|t| t.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        rusto::DetectTextResult::Spatial(s) => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_models_dir_in_finds_cwd_relative_dir() {
        // The repository has the models; tests run with the repository root as CWD.
        // В репозитории есть модели; тесты запускаются с корнем репозитория как CWD.
        let dir = PathBuf::from("models");
        let r = resolve_models_dir_in(&dir, None).unwrap();
        assert!(has_models(&r));
    }

    #[test]
    fn resolve_models_dir_in_finds_exe_relative_dir() {
        // Simulated: the CWD-relative lookup fails (no such name),
        // but the same name exists under the "exe" directory.
        // Имитация: поиск относительно CWD не удаётся (нет такого имени),
        // но то же имя есть под каталогом «exe».
        let tmp = std::env::temp_dir().join("docworks-ocr-resolve-test");
        let exe_dir = tmp.join("exe");
        std::fs::create_dir_all(exe_dir.join("mymodels")).unwrap();
        for f in ["det.rten", "rec.mnn", "dict.txt"] {
            std::fs::write(exe_dir.join("mymodels").join(f), b"x").unwrap();
        }
        // "mymodels" is not found relative to CWD -> the exe-dir fallback kicks in.
        // "mymodels" нет относительно CWD → срабатывает откат к каталогу exe.
        let r = resolve_models_dir_in(Path::new("mymodels"), Some(&exe_dir)).unwrap();
        assert_eq!(r, exe_dir.join("mymodels"));
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn resolve_models_dir_in_reports_missing_models() {
        let e = resolve_models_dir_in(Path::new("no-such-models-xyz"), None).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::NOT_FOUND);
        let e = resolve_models_dir_in(Path::new("no-such-models-xyz"), Some(Path::new("elsewhere")))
            .unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn resolve_models_dir_in_absolute_path_is_used_verbatim() {
        let tmp = std::env::temp_dir().join("docworks-ocr-abs-test");
        std::fs::create_dir_all(&tmp).unwrap();
        for f in ["det.rten", "rec.mnn", "dict.txt"] {
            std::fs::write(tmp.join(f), b"x").unwrap();
        }
        let r = resolve_models_dir_in(&tmp, None).unwrap();
        assert!(r.is_absolute());
        assert_eq!(r, tmp);
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn build_initialize_config_requires_all_three_files() {
        let tmp = std::env::temp_dir().join("docworks-ocr-cfg-test");
        std::fs::create_dir_all(&tmp).unwrap();
        let e = build_initialize_config(&tmp).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        // All files in place -> the configuration is built.
        // Все файлы на месте → конфигурация собирается.
        for f in ["det.rten", "rec.mnn", "dict.txt"] {
            std::fs::write(tmp.join(f), b"x").unwrap();
        }
        assert!(build_initialize_config(&tmp).is_ok());
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn exe_dir_points_to_the_running_binary_dir() {
        let dir = exe_dir().expect("the test executable always has a directory");
        let exe = std::env::current_exe().unwrap();
        assert_eq!(dir, exe.parent().unwrap().to_path_buf());
        assert!(dir.is_dir());
    }

    #[test]
    fn resolve_models_dir_uses_cwd_and_exe_dirs() {
        let r = resolve_models_dir("models").unwrap();
        assert!(has_models(&r));
        let e = resolve_models_dir("no-such-models-xyz").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::NOT_FOUND);
    }

    #[test]
    fn collect_text_handles_both_result_shapes() {
        let line = |t: &str| {
            rusto::TextResult::from_coords(0.0, 0.0, 10.0, 5.0, t.to_string(), 0.9)
        };
        let structured = rusto::DetectTextResult::Structured(vec![
            line("  first  "),
            line("   "), // whitespace only -> dropped
            line("second"),
        ]);
        assert_eq!(collect_text(structured), "first\nsecond");
        assert_eq!(collect_text(rusto::DetectTextResult::Spatial("raw".into())), "raw");
    }

    #[test]
    fn backend_label_reports_cpu_without_gpu_feature() {
        // Without the `gpu` feature no backend registration ever happens,
        // so the label must report CPU.
        // Без фичи `gpu` регистрация бэкендов никогда не происходит,
        // поэтому метка обязана отчитываться CPU.
        assert_eq!(ocr_backend_label(), "CPU");
    }

    #[test]
    fn backend_label_maps_flag_to_both_labels() {
        // The pure mapping covers both outcomes without touching the
        // process-global flag (whose value is fixed by the build).
        // Чистое отображение покрывает оба исхода без изменения
        // процесс-глобального флага (его значение фиксировано сборкой).
        assert_eq!(backend_label(true), "GPU");
        assert_eq!(backend_label(false), "CPU");
    }

    #[test]
    fn pool_lifecycle_and_recognition() {
        let pool = OcrPool::new(Path::new("models"), 2).expect("pool initialization");
        assert_eq!(pool.len(), 2);

        // The RAII wrapper is printed via Debug, without exposing the engine.
        // RAII-обёртка отрисовывается через Debug, не раскрывая движок.
        let a = pool.acquire().unwrap();
        let dbg = format!("{a:?}");
        assert!(dbg.contains("OcrEngine"));

        // Exhaust the pool, then make sure the RAII wrapper returns the engines.
        // Исчерпаем пул, затем убедимся, что RAII-обёртка возвращает движки.
        let b = pool.acquire().unwrap();
        let e = pool.acquire().unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
        drop(a);
        drop(b);
        assert!(pool.acquire().is_ok());

        // Real recognition of the fixture (any result is fine, the point is no API error).
        // Реальное распознавание фикстуры (любой результат ок, главное — не ошибка API).
        let png = std::fs::read("tests/fixtures/sample_invoice.png").unwrap();
        let _text = recognize(&pool, &png).unwrap(); // any result; the API must not fail

        // Malformed image bytes -> a recognition error as 500.
        // Некорректные байты изображения → ошибка распознавания как 500.
        let e = recognize(&pool, b"definitely-not-an-image").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn pool_new_reports_missing_model_file() {
        // All model files except one: the configuration check must fail
        // before any engine is created, so a pool of 0 engines is enough
        // (and cheap).
        // Все файлы моделей, кроме одного: проверка конфигурации должна упасть
        // до создания каких-либо движков, поэтому пул из 0 движков достаточен
        // (и дёшево).
        let tmp = std::env::temp_dir().join("docworks-ocr-pool-missing");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        for f in ["rec.mnn", "dict.txt"] {
            std::fs::write(tmp.join(f), b"x").unwrap();
        }
        let e = OcrPool::new(&tmp, 0).err().unwrap();
        assert_eq!(e.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn pool_new_reports_engine_init_failure() {
        // All files in place, but their bytes are junk: engine initialisation
        // must fail and produce 500.
        // Все файлы на месте, но их байты — мусор: инициализация движка
        // должна упасть и дать 500.
        let tmp = std::env::temp_dir().join("docworks-ocr-pool-junk");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        for f in ["det.rten", "rec.mnn", "dict.txt"] {
            std::fs::write(tmp.join(f), b"not-a-real-model").unwrap();
        }
        let e = OcrPool::new(&tmp, 1).err().unwrap();
        assert_eq!(e.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn acquire_on_poisoned_pool_is_internal_error() {
        let pool = OcrPool {
            engines: Mutex::new(Vec::new()),
            size: 1,
        };
        let pool = std::sync::Arc::new(pool);
        let worker = pool.clone();
        let handle = std::thread::spawn(move || {
            let mut guard = worker.engines.lock().unwrap();
            let _ = &mut guard;
            panic!("poisoning the pool lock");
        });
        assert!(handle.join().is_err());
        let e = pool.acquire().unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    }
}
