@echo off
rem ============================================================
rem  DocWorks — launcher для консольного режима (Windows, пример).
rem  Все переменные — DOCWORKS_*; значения ниже — дефолты сервиса.
rem  Изменяйте значения под себя; строки rem — комментарии.
rem  Файл в UTF-8 (кодировка включается командой chcp 65001).
rem ============================================================
chcp 65001 >nul
setlocal

rem TCP-порт сервиса (дефолт 12549)
set DOCWORKS_PORT=12549

rem Корневой каталог, относительно которого разрешаются file/files (дефолт "." — каталог запуска)
set DOCWORKS_FILE_ROOT=.

rem Каталог с 4 шрифтами DejaVuSans для markdown - PDF (дефолт "fonts")
set DOCWORKS_FONTS_DIR=fonts

rem Каталог с det.rten, rec.mnn, dict.txt (дефолт "models")
set DOCWORKS_OCR_MODELS_DIR=models

rem Количество движков OCR в пуле; 0 - OCR выключен (дефолт 4)
set DOCWORKS_OCR_POOL_SIZE=4

rem Максимум страниц PDF за один запрос OCR (дефолт 30)
set DOCWORKS_MAX_PAGES=30

rem Масштаб растеризации PDF, 1.0 = 72 dpi (дефолт 2.0)
set DOCWORKS_PDF_RENDER_SCALE=2.0

rem API-ключ: задан - аутентификация и bind на все интерфейсы;
rem пустой - только 127.0.0.1, без ключей (дефолт: пустой)
set DOCWORKS_API_KEY=

rem 1/true/yes/on - bind на все интерфейсы БЕЗ API-ключа (не рекомендуется)
set DOCWORKS_ALLOW_PUBLIC_BIND=0

rem (Windows, опционально) явный путь к pdfium.dll; пусто - автопоиск (дефолт: пусто)
set DOCWORKS_PDFIUM_PATH=

rem Файл лога (append); пусто - logs/docworks.log рядом с exe (дефолт: пусто)
set DOCWORKS_LOG_FILE=

rem --------------------------------------------------------------
rem  Запуск (консольный режим: без аргументов).
rem  Остановка - Ctrl+C в этом окне.
rem --------------------------------------------------------------
"%~dp0target\release\docworks.exe"
endlocal
