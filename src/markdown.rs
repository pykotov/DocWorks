use std::path::Path;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use printpdf::{
    Color, FontId, Greyscale, Line, LinePoint, Mm, Op, ParsedFont, PdfDocument, PdfFontHandle,
    PdfPage, PdfSaveOptions, Point, Pt, TextItem, TextMatrix,
};

use crate::error::ApiError;
use crate::to_pdf::PageSize;

/// Visual style classes derived from Markdown syntax.
///
/// Визуальные классы стилей, выведенные из синтаксиса Markdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    H1,
    H2,
    H3,
    Body,
    Code,
    ListItem,
    Quote,
    Table,
}

/// (font size, line height) in PDF points for each style.
///
/// (размер шрифта, высота строки) в PDF-точках для каждого стиля.
pub fn style_metrics(style: Style) -> (f32, f32) {
    match style {
        Style::H1 => (20.0, 30.0),
        Style::H2 => (16.0, 24.0),
        Style::H3 => (13.0, 19.0),
        Style::Body | Style::ListItem | Style::Quote => (11.0, 16.0),
        Style::Code => (9.5, 14.0),
        Style::Table => (10.0, 15.0),
    }
}

/// The gap (in points) a horizontal rule takes up as a vertical spacer.
///
/// Отступ (в пунктах), который занимает горизонтальная линия как разделитель.
const RULE_GAP_PT: f32 = 12.0;

/// The extra space (in points) left below a table's bottom rule, so that
/// the following text does not touch the grid.
///
/// Дополнительное место (в пунктах) под нижней линией таблицы, чтобы
/// следующий текст не упирался в рамку.
const TABLE_TRAIL_PT: f32 = 12.0;

/// Padding (in points) between a table cell's border and its text.
///
/// Отступ (в пунктах) между рамкой ячейки таблицы и её текстом.
const CELL_PAD_PT: f32 = 4.0;

/// One styled fragment of a logical line (a "run").
///
/// Стилевой фрагмент логической строки («ран»).
///
/// Flags are OR-composed over the nesting: `**bold ~~struck~~**` is one run
/// with both `bold` and `strike` set.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub mono: bool,
}

/// A parsed Markdown block.
///
/// Разобранный блок Markdown.
///
/// * `Text` — a styled paragraph/heading/etc.; each inner vector is one
///   logical line (a hard break starts a new one) made of styled runs;
/// * `Table` — rows of cells; each cell is a list of styled runs
///   (single logical line, wrapped later at layout time);
/// * `Rule` — a horizontal rule (rendered as a vertical gap).
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text { style: Style, lines: Vec<Vec<Run>> },
    Table { rows: Vec<Vec<Vec<Run>>> },
    Rule,
}

/// One unsplittable unit of a page: a wrapped text line, a table row
/// (with its wrapped cells and column widths) or a rule spacer.
///
/// Неразрывная единица страницы: перенесённая строка текста, строка
/// таблицы (с перенесёнными ячейками и ширинами колонок) или разделитель.
#[derive(Debug, Clone, PartialEq)]
pub enum PageUnit {
    Line { style: Style, runs: Vec<Run>, top: f32 },
    Row { cells: Vec<Vec<Vec<Run>>>, top: f32, col_widths: Vec<f32> },
    Rule { top: f32 },
}

/// The four DejaVu faces used for rendering, registered in the PDF document.
///
/// Четыре начертания DejaVu, используемые для рендеринга,
/// зарегистрированные в PDF-документе.
pub struct FontSet {
    regular: ParsedFont,
    bold: ParsedFont,
    oblique: ParsedFont,
    mono: ParsedFont,
    regular_id: FontId,
    bold_id: FontId,
    oblique_id: FontId,
    mono_id: FontId,
}

impl std::fmt::Debug for FontSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontSet").finish_non_exhaustive()
    }
}

impl FontSet {
    fn load_one(doc: &mut PdfDocument, dir: &Path, name: &str) -> Result<(ParsedFont, FontId), ApiError> {
        let path = dir.join(name);
        let bytes = std::fs::read(&path).map_err(|e| {
            ApiError::internal(format!(
                "не удалось прочитать шрифт {}: {e} / failed to read font {}: {e}",
                path.display(),
                path.display()
            ))
        })?;
        let mut warnings = Vec::new();
        let font = ParsedFont::from_bytes(&bytes, 0, &mut warnings).ok_or_else(|| {
            ApiError::internal(format!(
                "не удалось разобрать шрифт {} / failed to parse font {}",
                path.display(),
                path.display()
            ))
        })?;
        let font_id = doc.add_font(&font);
        Ok((font, font_id))
    }

    /// Load and register all four faces from `dir` (DejaVuSans*.ttf expected).
    ///
    /// Загружает и регистрирует все четыре начертания из `dir`
    /// (ожидаются: DejaVuSans*.ttf).
    pub fn load(doc: &mut PdfDocument, dir: &Path) -> Result<Self, ApiError> {
        let (regular, regular_id) = Self::load_one(doc, dir, "DejaVuSans.ttf")?;
        let (bold, bold_id) = Self::load_one(doc, dir, "DejaVuSans-Bold.ttf")?;
        let (oblique, oblique_id) = Self::load_one(doc, dir, "DejaVuSans-Oblique.ttf")?;
        let (mono, mono_id) = Self::load_one(doc, dir, "DejaVuSansMono.ttf")?;
        Ok(Self {
            regular,
            bold,
            oblique,
            mono,
            regular_id,
            bold_id,
            oblique_id,
            mono_id,
        })
    }

    /// The base face for a style (ignoring per-run flags).
    ///
    /// Базовое начертание стиля (без учёта пофрагментных флагов).
    fn font(&self, style: Style) -> &ParsedFont {
        match style {
            Style::H1 | Style::H2 | Style::H3 => &self.bold,
            Style::Code => &self.mono,
            Style::Quote => &self.oblique,
            Style::Body | Style::ListItem | Style::Table => &self.regular,
        }
    }

    /// The face for a run: mono wins, then bold, then italic, then the
    /// style's base face.
    ///
    /// Начертание ранa: моноширинное приоритетнее, затем жирное,
    /// затем курсивное, затем базовое начертание стиля.
    fn face(&self, style: Style, run: &Run) -> &ParsedFont {
        if run.mono {
            &self.mono
        } else if run.bold {
            &self.bold
        } else if run.italic {
            &self.oblique
        } else {
            self.font(style)
        }
    }

    /// The registered font id for a run.
    ///
    /// Зарегистрированный идентификат шрифта для ранa.
    fn font_id(&self, style: Style, run: &Run) -> FontId {
        if run.mono {
            self.mono_id.clone()
        } else if run.bold {
            self.bold_id.clone()
        } else if run.italic {
            self.oblique_id.clone()
        } else {
            match style {
                Style::H1 | Style::H2 | Style::H3 => self.bold_id.clone(),
                Style::Code => self.mono_id.clone(),
                Style::Quote => self.oblique_id.clone(),
                Style::Body | Style::ListItem | Style::Table => self.regular_id.clone(),
            }
        }
    }

    fn handle(&self, style: Style, run: &Run) -> PdfFontHandle {
        PdfFontHandle::External(self.font_id(style, run))
    }

    /// Width of `run` in points at the style `style`'s size, in the run's
    /// own face.
    ///
    /// Ширина ранa в пунктах при размере стиля `style`, в собственном
    /// начертании ранa.
    pub fn text_width(&self, style: Style, run: &Run) -> f32 {
        let (size, _) = style_metrics(style);
        let font = self.face(style, run);
        let upem = font.get_font_metrics().units_per_em as f32;
        let mut total = 0.0f32;
        for c in run.text.chars() {
            let adv = match font.lookup_glyph_index(c as u32) {
                Some(g) => font.get_horizontal_advance(g) as f32,
                None => upem / 2.0,
            };
            total += adv;
        }
        total * size / upem
    }
}

/// Append inline text to a logical line as a styled run.
///
/// Adjacent text with identical styling is merged into the last run.
/// Empty (or whitespace-only) input is ignored.
///
/// Дописывает инлайн-текст к логической строке как стилизованный ран.
///
/// Соседний текст с одинаковым оформлением сливается с последним раном.
/// Пустой (или состоящий из пробелов) ввод игнорируется.
fn push_run(line: &mut Vec<Run>, text: &str, bold: bool, italic: bool, strike: bool, mono: bool) {
    if text.trim().is_empty() {
        return;
    }
    if let Some(last) = line.last_mut() {
        if last.bold == bold && last.italic == italic && last.strike == strike && last.mono == mono {
            last.text.push_str(text);
            return;
        }
    }
    line.push(Run {
        text: text.to_string(),
        bold,
        italic,
        strike,
        mono,
    });
}

/// Append a space to a logical line, using the styling of the last run
/// (or plain styling for an empty line).
///
/// Дописывает пробел к логической строке, оформляя его по последнему
/// рану (или без оформления для пустой строки).
fn push_space(line: &mut Vec<Run>, bold: bool, italic: bool, strike: bool, mono: bool) {
    if let Some(last) = line.last_mut() {
        last.text.push(' ');
    } else {
        line.push(Run {
            text: " ".to_string(),
            bold,
            italic,
            strike,
            mono,
        });
    }
}

/// Split the runs of one logical line into single words, keeping each
/// word's styling.
///
/// Разбивает раны логической строки на отдельные слова, сохраняя
/// оформление каждого слова.
fn words_of(logical: &[Run]) -> Vec<Run> {
    let mut words = Vec::new();
    for r in logical {
        for w in r.text.split_whitespace() {
            words.push(Run {
                text: w.to_string(),
                bold: r.bold,
                italic: r.italic,
                strike: r.strike,
                mono: r.mono,
            });
        }
    }
    words
}

/// Wrap the styled words of one logical line into visual lines no wider
/// than `max_width` points.
///
/// Wrapping is greedy, on space-separated words; a word's width is
/// measured in its own face and the separating space is measured with the
/// face of the preceding word. A single word wider than the limit goes
/// onto its own line (never cut in the middle). An empty logical line
/// yields one empty line.
///
/// Разбивает стилизованные слова логической строки на визуальные строки
/// шириной не более `max_width` пунктов.
///
/// Перенос жадный, по словам, разделённым пробелами; ширина слова
/// измеряется в его собственном начертании, а разделительный пробел —
/// в начертании предшествующего слова. Одинокое слово шире лимита
/// ставится на отдельную строку (не режется посередине). Пустая
/// логическая строка даёт одну пустую строку.
pub fn wrap_runs(logical: &[Run], max_width: f32, measure: impl Fn(&Run) -> f32) -> Vec<Vec<Run>> {
    let words = words_of(logical);
    if words.is_empty() {
        return vec![Vec::new()];
    }
    let mut lines: Vec<Vec<Run>> = Vec::new();
    let mut cur: Vec<Run> = Vec::new();
    let mut cur_w = 0.0f32;
    for word in words {
        let w = measure(&word);
        if cur.is_empty() {
            cur.push(word);
            cur_w = w;
            continue;
        }
        let last = cur.last().unwrap();
        let sw = measure(&Run {
            text: " ".to_string(),
            bold: last.bold,
            italic: last.italic,
            strike: last.strike,
            mono: last.mono,
        });
        if cur_w + sw + w <= max_width {
            let same = {
                let last = cur.last().unwrap();
                last.bold == word.bold
                    && last.italic == word.italic
                    && last.strike == word.strike
                    && last.mono == word.mono
            };
            if same {
                let last = cur.last_mut().unwrap();
                last.text.push(' ');
                last.text.push_str(&word.text);
            } else {
                cur.push(word);
            }
            cur_w += sw + w;
        } else {
            lines.push(std::mem::take(&mut cur));
            cur.push(word);
            cur_w = w;
        }
    }
    lines.push(cur);
    lines
}

/// One inline-style context pushed onto the stack (Strong/Emphasis/
/// Strikethrough); the active flags are the OR of all entries.
///
/// Контекст инлайн-оформления (Strong/Emphasis/Strikethrough),
/// нажатый в стек; активные флаги — побитовое ИЛИ всех записей.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Flags {
    bold: bool,
    italic: bool,
    strike: bool,
}

fn flags_of(stack: &[Flags]) -> (bool, bool, bool) {
    let mut bold = false;
    let mut italic = false;
    let mut strike = false;
    for f in stack {
        bold |= f.bold;
        italic |= f.italic;
        strike |= f.strike;
    }
    (bold, italic, strike)
}

/// Convert raw Markdown into a flat list of blocks.
///
/// Supported: headings (h1-h6), paragraphs, inline styles (bold, italic,
/// strikethrough, inline code), code blocks (fenced or indented), bullet
/// and numbered lists, quotes, GFM tables and horizontal rules.
///
/// Преобразует исходный Markdown в плоский список блоков.
///
/// Поддерживаются заголовки (h1-h6), абзацы, инлайн-оформление
/// (жирный, курсив, зачёркнутый, инлайн-код), кодовые блоки (в заборе или
/// с отступом), маркированные и нумерованные списки, цитаты, таблицы GFM
/// и горизонтальные линии.
pub fn parse_blocks(md: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut lines: Vec<Vec<Run>> = Vec::new(); // logical lines of the block being built
    let mut line: Vec<Run> = Vec::new(); // runs of the current logical line
    let mut style_stack: Vec<Flags> = Vec::new();
    let mut ctx = Style::Body; // style of the current block-level context
    let mut in_code = false;
    let mut code_lines: Vec<Vec<Run>> = Vec::new();
    let mut row_cells: Vec<Vec<Run>> = Vec::new();
    let mut table_rows: Vec<Vec<Vec<Run>>> = Vec::new();

    fn flush(blocks: &mut Vec<Block>, lines: &mut Vec<Vec<Run>>, line: &mut Vec<Run>, style: Style) {
        if !line.is_empty() {
            lines.push(std::mem::take(line));
        }
        if !lines.is_empty() {
            blocks.push(Block::Text {
                style,
                lines: std::mem::take(lines),
            });
        }
    }

    for event in Parser::new_ext(
        md,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_GFM,
    ) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    style_stack.clear();
                    ctx = match level {
                        HeadingLevel::H1 => Style::H1,
                        HeadingLevel::H2 => Style::H2,
                        _ => Style::H3,
                    };
                }
                Tag::CodeBlock(_) => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    in_code = true;
                }
                Tag::BlockQuote(_) => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    style_stack.clear();
                    ctx = Style::Quote;
                }
                Tag::List(_) => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    style_stack.clear();
                }
                Tag::Item => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    style_stack.clear();
                    ctx = Style::ListItem;
                }
                Tag::Table(_) => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    style_stack.clear();
                }
                Tag::Strong => style_stack.push(Flags { bold: true, italic: false, strike: false }),
                Tag::Emphasis => style_stack.push(Flags { bold: false, italic: true, strike: false }),
                Tag::Strikethrough => style_stack.push(Flags { bold: false, italic: false, strike: true }),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    ctx = Style::Body;
                }
                TagEnd::CodeBlock => {
                    in_code = false;
                    // Code text ends with a newline; drop the empty lines it
                    // splits into, but keep the inner empty ones.
                    // Текст кода заканчивается переводом строки; убираем
                    // пустые строки, на которые он разбивается, но
                    // сохраняем внутренние пустые.
                    while code_lines.last().is_some_and(|l| l.is_empty()) {
                        code_lines.pop();
                    }
                    blocks.push(Block::Text {
                        style: Style::Code,
                        lines: std::mem::take(&mut code_lines),
                    });
                }
                TagEnd::BlockQuote(_) => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    ctx = Style::Body;
                }
                TagEnd::Item => flush(&mut blocks, &mut lines, &mut line, ctx),
                TagEnd::List(_) => {
                    flush(&mut blocks, &mut lines, &mut line, ctx);
                    ctx = Style::Body;
                }
                // Each paragraph is its own block, so adjacent paragraphs do
                // not merge into one.
                // Каждый абзац — собственный блок, поэтому соседние
                // абзацы не сливаются в один.
                TagEnd::Paragraph => flush(&mut blocks, &mut lines, &mut line, ctx),
                TagEnd::TableCell => {
                    row_cells.push(std::mem::take(&mut line));
                }
                // In pulldown-cmark 0.13 the header row is emitted as
                // TableHead (the cells are its direct children); body rows are TableRow.
                // В pulldown-cmark 0.13 заголовочная строка эмитится как
                // TableHead (ячейки — её прямые потомки); строки тела — TableRow.
                TagEnd::TableRow | TagEnd::TableHead => {
                    table_rows.push(std::mem::take(&mut row_cells));
                }
                TagEnd::Table => {
                    blocks.push(Block::Table {
                        rows: std::mem::take(&mut table_rows),
                    });
                }
                TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough => {
                    let _ = style_stack.pop();
                }
                _ => {}
            },
            Event::Text(t) => {
                if in_code {
                    for l in t.as_ref().split('\n') {
                        let runs: Vec<Run> = if l.trim().is_empty() {
                            Vec::new()
                        } else {
                            vec![Run {
                                text: l.to_string(),
                                bold: false,
                                italic: false,
                                strike: false,
                                mono: true,
                            }]
                        };
                        code_lines.push(runs);
                    }
                } else {
                    let (bold, italic, strike) = flags_of(&style_stack);
                    push_run(&mut line, t.as_ref(), bold, italic, strike, false);
                }
            }
            // pulldown-cmark never emits `Event::Code` inside a code block.
            // pulldown-cmark никогда не эмитит `Event::Code` внутри кодового блока.
            Event::Code(t) => {
                let (bold, italic, strike) = flags_of(&style_stack);
                push_run(&mut line, &t, bold, italic, strike, true);
            }
            Event::SoftBreak => {
                // A soft break is rendered as a space.
                // Мягкий перенос отображается пробелом.
                let (bold, italic, strike) = flags_of(&style_stack);
                push_space(&mut line, bold, italic, strike, false);
            }
            Event::HardBreak => {
                lines.push(std::mem::take(&mut line));
            }
            Event::Rule => {
                flush(&mut blocks, &mut lines, &mut line, ctx);
                style_stack.clear();
                ctx = Style::Body;
                blocks.push(Block::Rule);
            }
            _ => {}
        }
    }
    flush(&mut blocks, &mut lines, &mut line, Style::Body);
    blocks
}

/// Compute a table's column widths and wrap its cells to them.
///
/// Each column has a floor — its longest word plus 2× the cell padding
/// (words are never cut, so a column can never be useful narrower than
/// that) — and an ideal — its widest cell plus the same padding. If the
/// ideals fit into the usable width they are used as is; otherwise every
/// column keeps its floor and the remaining width is split between the
/// columns in proportion to their extra (ideal − floor) demand. Only when
/// even the floors do not fit are they squeezed proportionally (unavoidable
/// overflow, best effort). Cells are then wrapped to their column's inner
/// width.
///
/// Вычисляет ширину колонок таблицы и переносит её ячейки.
///
/// У каждой колонки есть нижняя граница — самое длинное слово плюс 2×
/// отступ (слова не переламываются, поэтому уже этого колонка бесполезна)
/// и идеал — самая широкая ячейка плюс тот же отступ. Если идеалы
/// помещаются в доступную ширину — они используются как есть; иначе
/// каждая колонка сохраняет свою границу, а оставшаяся ширина делится
/// пропорционально «дополнительной» (идеал − граница) потребности.
/// Только если не помещаются даже границы, их сжимают пропорционально
/// (неизбежное переполнение, по возможности). Затем ячейки переносятся
/// по внутренней ширине колонки.
fn layout_table(
    fonts: &FontSet,
    rows: &[Vec<Vec<Run>>],
    usable_w_pt: f32,
) -> (Vec<f32>, Vec<Vec<Vec<Vec<Run>>>>) {
    let n_cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut min_w = vec![0.0f32; n_cols];
    let mut ideal = vec![0.0f32; n_cols];
    for row in rows {
        for (c, cell) in row.iter().enumerate() {
            let w: f32 = cell.iter().map(|r| fonts.text_width(Style::Table, r)).sum();
            ideal[c] = ideal[c].max(w);
            // The longest word in the cell is the unbreakable minimum.
            // Самое длинное слово в ячейке — неразрывный минимум.
            let mw = words_of(cell)
                .iter()
                .map(|word| fonts.text_width(Style::Table, word))
                .fold(0.0f32, f32::max);
            min_w[c] = min_w[c].max(mw);
        }
    }
    for w in min_w.iter_mut() {
        *w += 2.0 * CELL_PAD_PT;
    }
    for w in ideal.iter_mut() {
        *w += 2.0 * CELL_PAD_PT;
    }
    let sum_min: f32 = min_w.iter().sum();
    let sum_ideal: f32 = ideal.iter().sum();
    let col_widths = if sum_min >= usable_w_pt && sum_min > 0.0 {
        // Not even the unbreakable words fit: squeeze them evenly.
        // Не помещаются даже неразрывные слова: сжимаем их равномерно.
        let scale = usable_w_pt / sum_min;
        min_w.iter().map(|w| w * scale).collect()
    } else if sum_ideal <= usable_w_pt {
        ideal
    } else {
        // Split the leftover between columns by their extra demand.
        // Делим остаток между колонками по их дополнительной потребности.
        let share = (usable_w_pt - sum_min) / (sum_ideal - sum_min);
        min_w.iter().zip(&ideal).map(|(m, i)| m + (i - m) * share).collect()
    };
    let mut wrapped_rows = Vec::with_capacity(rows.len());
    for row in rows {
        let mut wrapped_cells = Vec::with_capacity(n_cols);
        for c in 0..n_cols {
            let cell = row.get(c).cloned().unwrap_or_default();
            let limit = (col_widths[c] - 2.0 * CELL_PAD_PT).max(1.0);
            wrapped_cells.push(wrap_runs(&cell, limit, |r| fonts.text_width(Style::Table, r)));
        }
        wrapped_rows.push(wrapped_cells);
    }
    (col_widths, wrapped_rows)
}

/// Distribute blocks across pages of `usable_w_pt` × `usable_h_pt`.
///
/// A table row is unsplittable: it moves whole to the next page when it
/// does not fit.
///
/// Распределяет блоки по страницам `usable_w_pt` × `usable_h_pt`.
///
/// Строка таблицы неразрывна: если она не помещается, она целиком
/// уходит на следующую страницу.
pub fn paginate(
    blocks: &[Block],
    fonts: &FontSet,
    usable_w_pt: f32,
    usable_h_pt: f32,
) -> Vec<Vec<PageUnit>> {
    struct Builder {
        pages: Vec<Vec<PageUnit>>,
        current: Vec<PageUnit>,
        used: f32,
        usable_h_pt: f32,
    }
    impl Builder {
        /// Start a new page when the next unit of `height` would overflow
        /// the current one.
        ///
        /// Если следующая единица высотой `height` не помещается в текущую
        /// страницу — начинаем новую.
        fn break_page(&mut self, height: f32) {
            if self.used + height > self.usable_h_pt && !self.current.is_empty() {
                self.pages.push(std::mem::take(&mut self.current));
                self.used = 0.0;
            }
        }

        /// Close the last (possibly empty) page.
        ///
        /// Закрыть последнюю (возможно пустую) страницу.
        fn finish(self) -> Vec<Vec<PageUnit>> {
            let mut pages = self.pages;
            // Even an empty document gets one (empty) page.
            // Даже пустой документ получает одну (пустую) страницу.
            pages.push(self.current);
            pages
        }
    }
    let mut b = Builder {
        pages: Vec::new(),
        current: Vec::new(),
        used: 0.0,
        usable_h_pt,
    };

    for block in blocks {
        match block {
            Block::Rule => {
                b.break_page(RULE_GAP_PT);
                b.current.push(PageUnit::Rule { top: b.used });
                b.used += RULE_GAP_PT;
            }
            Block::Text { style, lines } => {
                let leading = style_metrics(*style).1;
                let bullet = *style == Style::ListItem;
                for logical in lines {
                    let wrapped = wrap_runs(logical, usable_w_pt, |r| fonts.text_width(*style, r));
                    for wl in wrapped {
                        let runs = if bullet && !wl.is_empty() {
                            let mut v = vec![Run {
                                text: "• ".to_string(),
                                bold: false,
                                italic: false,
                                strike: false,
                                mono: false,
                            }];
                            v.extend(wl);
                            v
                        } else {
                            wl
                        };
                        b.break_page(leading);
                        b.current.push(PageUnit::Line {
                            style: *style,
                            runs,
                            top: b.used,
                        });
                        b.used += leading;
                    }
                }
            }
            Block::Table { rows } => {
                if rows.is_empty() {
                    continue;
                }
                let (col_widths, cell_lines) = layout_table(fonts, rows, usable_w_pt);
                let leading = style_metrics(Style::Table).1;
                for cells in cell_lines {
                    let max_lines = cells.iter().map(|c| c.len().max(1)).max().unwrap_or(1);
                    let height = leading * max_lines as f32;
                    b.break_page(height);
                    b.current.push(PageUnit::Row {
                        cells,
                        top: b.used,
                        col_widths: col_widths.clone(),
                    });
                    b.used += height;
                }
                // Breathing space below the table's bottom rule.
                // Воздух под нижней линией таблицы.
                b.used += TABLE_TRAIL_PT;
            }
        }
    }
    b.finish()
}

/// One straight line as a stroke operation.
///
/// Прямая линия как операция обводки.
fn line_op(x1: f32, y1: f32, x2: f32, y2: f32) -> Op {
    Op::DrawLine {
        line: Line {
            points: vec![
                LinePoint {
                    p: Point { x: Pt(x1), y: Pt(y1) },
                    bezier: false,
                },
                LinePoint {
                    p: Point { x: Pt(x2), y: Pt(y2) },
                    bezier: false,
                },
            ],
            is_closed: false,
        },
    }
}

/// Render one page: table grid first (stroke), then the text runs
/// (absolute `Tm` per run), then strikethrough lines (stroke).
///
/// Рендерит страницу: сначала сетка таблиц (обводка), затем текстовые
/// раны (абсолютный `Tm` для каждого ранa), затем линии зачёркивания
/// (обводка).
fn build_page(
    units: &[PageUnit],
    fonts: &FontSet,
    page_w_mm: f32,
    page_h_mm: f32,
    margin_pt: f32,
) -> PdfPage {
    let page_h_pt = page_h_mm * 2.54;
    let mut ops: Vec<Op> = Vec::new();
    let mut strikes: Vec<(f32, f32, f32, f32)> = Vec::new();

    let has_grid = units.iter().any(|u| matches!(u, PageUnit::Row { .. }));
    if has_grid {
        ops.push(Op::SetOutlineColor {
            col: Color::Greyscale(Greyscale::new(0.45, None)),
        });
        ops.push(Op::SetOutlineThickness { pt: Pt(0.8) });
    }
    for u in units {
        if let PageUnit::Row { cells, top, col_widths } = u {
            let leading = style_metrics(Style::Table).1;
            let max_lines = cells.iter().map(|c| c.len().max(1)).max().unwrap_or(1);
            let y_top = page_h_pt - margin_pt - top;
            let y_bot = y_top - leading * max_lines as f32;
            let mut x = margin_pt;
            for cw in col_widths {
                ops.push(line_op(x, y_top, x + cw, y_top));
                ops.push(line_op(x, y_bot, x + cw, y_bot));
                ops.push(line_op(x, y_top, x, y_bot));
                ops.push(line_op(x + cw, y_top, x + cw, y_bot));
                x += cw;
            }
        }
    }

    ops.push(Op::StartTextSection);
    for u in units {
        match u {
            PageUnit::Line { style, runs, top } => {
                let (size, _) = style_metrics(*style);
                let y = page_h_pt - margin_pt - top - 0.75 * size;
                let mut x = margin_pt;
                for run in runs {
                    if run.text.is_empty() {
                        continue;
                    }
                    let w = fonts.text_width(*style, run);
                    ops.push(Op::SetFont {
                        font: fonts.handle(*style, run),
                        size: Pt(size),
                    });
                    ops.push(Op::SetTextMatrix {
                        matrix: TextMatrix::Translate(Pt(x), Pt(y)),
                    });
                    ops.push(Op::ShowText {
                        items: vec![TextItem::Text(run.text.clone())],
                    });
                    if run.strike {
                        let ys = y + 0.3 * size;
                        strikes.push((x, ys, x + w, ys));
                    }
                    x += w;
                }
            }
            PageUnit::Rule { .. } => {}
            PageUnit::Row { cells, top, col_widths } => {
                let (size, leading) = style_metrics(Style::Table);
                let mut x = margin_pt;
                for (c, cell) in cells.iter().enumerate() {
                    let cw = col_widths.get(c).copied().unwrap_or(0.0);
                    for (li, runs) in cell.iter().enumerate() {
                        let y = page_h_pt - margin_pt - top - li as f32 * leading - 0.75 * size;
                        let mut cx = x + CELL_PAD_PT;
                        for run in runs {
                            if run.text.is_empty() {
                                continue;
                            }
                            let w = fonts.text_width(Style::Table, run);
                            ops.push(Op::SetFont {
                                font: fonts.handle(Style::Table, run),
                                size: Pt(size),
                            });
                            ops.push(Op::SetTextMatrix {
                                matrix: TextMatrix::Translate(Pt(cx), Pt(y)),
                            });
                            ops.push(Op::ShowText {
                                items: vec![TextItem::Text(run.text.clone())],
                            });
                            if run.strike {
                                let ys = y + 0.3 * size;
                                strikes.push((cx, ys, cx + w, ys));
                            }
                            cx += w;
                        }
                    }
                    x += cw;
                }
            }
        }
    }
    ops.push(Op::EndTextSection);

    if !strikes.is_empty() {
        ops.push(Op::SetOutlineColor {
            col: Color::Greyscale(Greyscale::new(0.0, None)),
        });
        ops.push(Op::SetOutlineThickness { pt: Pt(0.5) });
        for (x1, y1, x2, y2) in strikes {
            ops.push(line_op(x1, y1, x2, y2));
        }
    }

    PdfPage::new(Mm(page_w_mm), Mm(page_h_mm), ops)
}

/// Build a multi-page PDF from raw Markdown.
///
/// `fonts_dir` must contain the four DejaVuSans faces.
/// `margin_mm` — the page margin in millimetres.
///
/// Строит многостраничный PDF из исходного Markdown.
///
/// `fonts_dir` должен содержать четыре начертания DejaVuSans.
/// `margin_mm` — поле страницы в миллиметрах.
pub fn markdown_to_pdf(
    md: &str,
    fonts_dir: &Path,
    pagesize: PageSize,
    margin_mm: f32,
) -> Result<Vec<u8>, ApiError> {
    let (page_w_mm, page_h_mm) = pagesize.size_mm();
    let margin_pt = margin_mm.clamp(0.0, 60.0) * 2.54;
    let page_w_pt = page_w_mm * 2.54;
    let page_h_pt = page_h_mm * 2.54;
    let usable_w_pt = page_w_pt - margin_pt * 2.0;
    let usable_h_pt = page_h_pt - margin_pt * 2.0;

    let blocks = parse_blocks(md);
    if blocks.is_empty() {
        return Err(ApiError::bad_request(
            "в markdown нет ренерируемого содержимого / no renderable content in the markdown",
        ));
    }

    let mut doc = PdfDocument::new("DocWorks");
    let fonts = FontSet::load(&mut doc, fonts_dir)?;
    let pages = paginate(&blocks, &fonts, usable_w_pt, usable_h_pt);

    for units in &pages {
        doc.pages.push(build_page(units, &fonts, page_w_mm, page_h_mm, margin_pt));
    }

    let mut warnings = Vec::new();
    let bytes = doc.save(&PdfSaveOptions::default(), &mut warnings);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    fn fonts() -> FontSet {
        let mut doc = PdfDocument::new("t");
        FontSet::load(&mut doc, Path::new("fonts")).unwrap()
    }

    fn run(text: &str) -> Run {
        Run {
            text: text.to_string(),
            bold: false,
            italic: false,
            strike: false,
            mono: false,
        }
    }
    fn run_b(text: &str) -> Run {
        Run {
            text: text.to_string(),
            bold: true,
            italic: false,
            strike: false,
            mono: false,
        }
    }
    fn run_i(text: &str) -> Run {
        Run {
            text: text.to_string(),
            bold: false,
            italic: true,
            strike: false,
            mono: false,
        }
    }
    fn run_m(text: &str) -> Run {
        Run {
            text: text.to_string(),
            bold: false,
            italic: false,
            strike: false,
            mono: true,
        }
    }
    fn run_s(text: &str) -> Run {
        Run {
            text: text.to_string(),
            bold: false,
            italic: false,
            strike: true,
            mono: false,
        }
    }

    fn draws(ops: &[Op]) -> usize {
        ops.iter().filter(|o| matches!(o, Op::DrawLine { .. })).count()
    }
    fn texts(ops: &[Op]) -> usize {
        ops.iter().filter(|o| matches!(o, Op::ShowText { .. })).count()
    }
    fn page_ops(units: &[PageUnit]) -> Vec<Op> {
        let f = fonts();
        build_page(units, &f, 210.0, 297.0, 50.0).ops
    }

    /// Extract the (style, lines) of a `Block::Text`, panicking otherwise.
    fn text_block(b: &Block) -> (&Style, &[Vec<Run>]) {
        match b {
            Block::Text { style, lines } => (style, lines.as_slice()),
            other => panic!("expected Text, got {other:?}"),
        }
    }

    /// Extract the rows of a `Block::Table`, panicking otherwise.
    fn table_block(b: &Block) -> &[Vec<Vec<Run>>] {
        match b {
            Block::Table { rows } => rows.as_slice(),
            other => panic!("expected Table, got {other:?}"),
        }
    }

    /// Extract the line of an `Op::DrawLine`, panicking otherwise.
    fn draw_line(op: &Op) -> &Line {
        match op {
            Op::DrawLine { line } => line,
            other => panic!("expected DrawLine, got {other:?}"),
        }
    }

    #[test]
    fn style_metrics_are_known() {
        assert_eq!(style_metrics(Style::H1), (20.0, 30.0));
        assert_eq!(style_metrics(Style::H2), (16.0, 24.0));
        assert_eq!(style_metrics(Style::H3), (13.0, 19.0));
        assert_eq!(style_metrics(Style::Body), (11.0, 16.0));
        assert_eq!(style_metrics(Style::ListItem), (11.0, 16.0));
        assert_eq!(style_metrics(Style::Quote), (11.0, 16.0));
        assert_eq!(style_metrics(Style::Code), (9.5, 14.0));
        assert_eq!(style_metrics(Style::Table), (10.0, 15.0));
    }

    #[test]
    fn face_and_font_id_precedence() {
        let f = fonts();
        let m = run_m("x");
        let b = run_b("x");
        let i = run_i("x");
        let p = run("x");
        // `face` — mono beats bold beats italic beats the style base.
        assert!(std::ptr::eq(f.face(Style::Body, &m), &f.mono));
        assert!(std::ptr::eq(f.face(Style::Body, &b), &f.bold));
        assert!(std::ptr::eq(f.face(Style::Body, &i), &f.oblique));
        assert!(std::ptr::eq(f.face(Style::Body, &p), &f.regular));
        // the style base face
        assert!(std::ptr::eq(f.face(Style::Quote, &p), &f.oblique));
        assert!(std::ptr::eq(f.face(Style::Code, &p), &f.mono));
        assert!(std::ptr::eq(f.face(Style::H1, &p), &f.bold));
        // `font_id` mirrors the same precedence
        assert_eq!(f.font_id(Style::Body, &m), f.mono_id);
        assert_eq!(f.font_id(Style::Body, &b), f.bold_id);
        assert_eq!(f.font_id(Style::Body, &i), f.oblique_id);
        assert_eq!(f.font_id(Style::Body, &p), f.regular_id);
        assert_eq!(f.font_id(Style::H1, &p), f.bold_id);
        assert_eq!(f.font_id(Style::Quote, &p), f.oblique_id);
        assert_eq!(f.font_id(Style::Code, &p), f.mono_id);
    }

    #[test]
    fn push_run_merges_same_style_and_ignores_blank() {
        let mut line = Vec::new();
        push_run(&mut line, "a", true, false, false, false);
        push_run(&mut line, "b", true, false, false, false); // same style → merge
        assert_eq!(line.len(), 1);
        assert_eq!(line[0].text, "ab");
        assert!(line[0].bold);
        push_run(&mut line, "c", false, true, false, false); // italic → new run
        assert_eq!(line.len(), 2);
        assert!(line[1].italic);
        assert_eq!(line[1].text, "c");

        let mut blank = Vec::new();
        push_run(&mut blank, "   ", true, false, false, false); // whitespace-only → ignored
        assert!(blank.is_empty());
        push_run(&mut blank, "x", false, false, false, false);
        assert_eq!(blank.len(), 1);
    }

    #[test]
    fn push_space_uses_last_run_or_starts_plain() {
        let mut line = Vec::new();
        push_space(&mut line, true, false, false, false); // empty line → new run
        assert_eq!(line.len(), 1);
        assert_eq!(line[0].text, " ");
        assert!(line[0].bold);
        push_space(&mut line, false, false, false, false); // appends to last run
        assert_eq!(line.len(), 1);
        assert_eq!(line[0].text, "  ");
    }

    #[test]
    fn words_of_splits_preserving_style() {
        let logical = vec![run("aa bb"), run_b("cc")];
        let words = words_of(&logical);
        assert_eq!(words.len(), 3);
        assert_eq!(words[0].text, "aa");
        assert!(!words[0].bold);
        assert_eq!(words[1].text, "bb");
        assert!(!words[1].bold);
        assert_eq!(words[2].text, "cc");
        assert!(words[2].bold);
    }

    #[test]
    fn flags_of_or_composes() {
        assert_eq!(flags_of(&[]), (false, false, false));
        let s = vec![Flags {
            bold: true,
            italic: false,
            strike: false,
        }];
        assert_eq!(flags_of(&s), (true, false, false));
        let s = vec![
            Flags {
                bold: true,
                italic: false,
                strike: false,
            },
            Flags {
                bold: false,
                italic: true,
                strike: false,
            },
        ];
        assert_eq!(flags_of(&s), (true, true, false));
    }

    #[test]
    fn wrap_runs_empty_yields_one_empty_line() {
        let out = wrap_runs(&[], 100.0, |_| 1.0);
        assert_eq!(out.len(), 1);
        assert!(out[0].is_empty());
    }

    #[test]
    fn wrap_runs_short_line_merges_same_style() {
        let logical = vec![run("a"), run("b")];
        let out = wrap_runs(&logical, 10.0, |r| r.text.chars().count() as f32);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].len(), 1);
        assert_eq!(out[0][0].text, "a b");
    }

    #[test]
    fn wrap_runs_long_line_splits() {
        let logical = vec![run("aaa bbb ccc")];
        let out = wrap_runs(&logical, 7.0, |r| r.text.chars().count() as f32);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0][0].text, "aaa bbb");
        assert_eq!(out[1][0].text, "ccc");
    }

    #[test]
    fn wrap_runs_oversize_word_onto_its_own_line() {
        let logical = vec![run("aa longword")];
        let out = wrap_runs(&logical, 5.0, |r| r.text.chars().count() as f32);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0][0].text, "aa");
        assert_eq!(out[1][0].text, "longword");

        // a lone word wider than the limit still sits on a single line (never cut)
        let out = wrap_runs(&[run("longword")], 3.0, |r| r.text.chars().count() as f32);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0][0].text, "longword");
    }

    #[test]
    fn wrap_runs_keeps_distinct_style_separate() {
        let logical = vec![run_b("a"), run_i("b")];
        let out = wrap_runs(&logical, 10.0, |_| 1.0);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].len(), 2); // not merged
        assert!(out[0][0].bold);
        assert!(out[0][1].italic);
    }

    #[test]
    fn parse_blocks_headings_map_to_styles() {
        let blocks = parse_blocks("# H1\n\n## H2\n\n### H3\n\n#### H4");
        assert_eq!(blocks.len(), 4);
        let styles = blocks
            .iter()
            .map(|b| text_block(b).0)
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(styles, vec![Style::H1, Style::H2, Style::H3, Style::H3]);
    }

    #[test]
    fn parse_blocks_paragraph_is_body() {
        let blocks = parse_blocks("hello world");
        assert_eq!(blocks.len(), 1);
        assert!(matches!(blocks[0], Block::Text { style, .. } if style == Style::Body));
    }

    #[test]
    fn parse_blocks_inline_styles_become_runs() {
        let blocks = parse_blocks("a **bold** *it* ~~str~~ `code`");
        assert_eq!(blocks.len(), 1);
        let (style, lines) = text_block(&blocks[0]);
        assert_eq!(*style, Style::Body);
        let runs = &lines[0];
        assert!(runs.iter().any(|r| r.text == "bold" && r.bold && !r.italic && !r.strike && !r.mono));
        assert!(runs.iter().any(|r| r.text == "it" && !r.bold && r.italic && !r.strike && !r.mono));
        assert!(runs.iter().any(|r| r.text == "str" && !r.bold && !r.italic && r.strike && !r.mono));
        assert!(runs.iter().any(|r| r.text == "code" && !r.bold && !r.italic && !r.strike && r.mono));
    }

    #[test]
    fn parse_blocks_nested_bold_italic() {
        let blocks = parse_blocks("**a *b* c**");
        let (_, lines) = text_block(&blocks[0]);
        let runs = &lines[0];
        assert!(runs.iter().any(|r| r.text == "b" && r.bold && r.italic && !r.strike && !r.mono));
    }

    #[test]
    fn parse_blocks_soft_break_is_a_space() {
        let blocks = parse_blocks("aaa\nbbb");
        let (_, lines) = text_block(&blocks[0]);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].iter().any(|r| r.text.contains("aaa") && r.text.contains("bbb")));
    }

    #[test]
    fn parse_blocks_hard_break_is_a_new_line() {
        let blocks = parse_blocks("aaa  \nbbb");
        let (_, lines) = text_block(&blocks[0]);
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn parse_blocks_code_block_is_mono() {
        let blocks = parse_blocks("```rust\nlet x = 1;\n```");
        let (style, lines) = text_block(&blocks[0]);
        assert_eq!(*style, Style::Code);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].iter().all(|r| r.mono));
        assert!(lines[0][0].text.contains("let x = 1;"));
    }

    #[test]
    fn parse_blocks_bullet_list_items() {
        let blocks = parse_blocks("- one\n- two");
        assert_eq!(blocks.len(), 2);
        assert!(blocks
            .iter()
            .all(|b| matches!(b, Block::Text { style, .. } if *style == Style::ListItem)));
    }

    #[test]
    fn parse_blocks_quote() {
        let blocks = parse_blocks("> quoted words");
        assert_eq!(blocks.len(), 1);
        assert!(matches!(blocks[0], Block::Text { style, .. } if style == Style::Quote));
    }

    #[test]
    fn parse_blocks_table_rows_and_cells() {
        let md = "| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |";
        let blocks = parse_blocks(md);
        assert_eq!(blocks.len(), 1);
        let rows = table_block(&blocks[0]);
        assert_eq!(rows.len(), 3);
        for row in rows {
            assert_eq!(row.len(), 2);
        }
    }

    #[test]
    fn parse_blocks_rule() {
        let blocks = parse_blocks("---");
        assert_eq!(blocks.len(), 1);
        assert!(matches!(blocks[0], Block::Rule));
    }

    #[test]
    fn parse_blocks_empty_input_yields_no_blocks() {
        assert!(parse_blocks("").is_empty());
    }

    #[test]
    fn layout_table_widths_include_padding() {
        let f = fonts();
        let a = run_b("AAAA");
        let b = run("B");
        let rows = vec![vec![vec![a.clone()], vec![b.clone()]]];
        let (col_widths, wrapped) = layout_table(&f, &rows, 1000.0);
        assert_eq!(col_widths.len(), 2);
        let w_a = f.text_width(Style::Table, &a);
        assert!((col_widths[0] - (w_a + 2.0 * CELL_PAD_PT)).abs() < 1e-6);
        assert!(col_widths[0] > 2.0 * CELL_PAD_PT);
        assert_eq!(wrapped.len(), 1);
        assert_eq!(wrapped[0].len(), 2);
        assert_eq!(wrapped[0][0].len(), 1);
    }

    #[test]
    fn layout_table_keeps_mixed_style_runs_separate() {
        let f = fonts();
        // A cell holding two adjacent words in different faces: the normal
        // word carries the separating space (as real inline parsing produces)
        // plus one slack space so both words land on the same visual line,
        // where they must remain two runs, not be merged into one.
        // Ячейка с двумя соседними словами в разных начертаниях: обычное слово
        // несёт разделительный пробел (как даёт парсинг инлайна) плюс лишний
        // пробел, чтобы оба слова встали на одну строку и не слились в один.
        let cell = vec![run("AA  "), run_b("BB")];
        let rows = vec![vec![cell]];
        let (_, wrapped) = layout_table(&f, &rows, 1000.0);
        assert_eq!(wrapped.len(), 1); // one row
        assert_eq!(wrapped[0].len(), 1); // one cell
        let lines = &wrapped[0][0];
        assert_eq!(lines.len(), 1); // both words fit on one visual line
        let line = &lines[0];
        assert_eq!(line.len(), 2); // not merged into a single run
        assert_eq!(line[0].text, "AA");
        assert!(!line[0].bold);
        assert_eq!(line[1].text, "BB");
        assert!(line[1].bold);
    }

    #[test]
    fn layout_table_scales_down_when_too_wide() {
        let f = fonts();
        let rows = vec![vec![vec![run_b("AAAA")], vec![run("B")]]];
        let usable = 10.0;
        let (col_widths, _) = layout_table(&f, &rows, usable);
        let total: f32 = col_widths.iter().sum();
        assert!(total < 1000.0);
        assert!((total - usable).abs() < 1e-4);
    }

    #[test]
    fn layout_table_pads_ragged_rows() {
        let f = fonts();
        let rows = vec![vec![vec![run("A")], vec![run("B")]], vec![vec![run("C")]]];
        let (cw, wrapped) = layout_table(&f, &rows, 1000.0);
        assert_eq!(cw.len(), 2);
        assert_eq!(wrapped[1].len(), 2); // second row padded to two columns
    }

    #[test]
    fn layout_table_keeps_unbreakable_words_unscaled() {
        let f = fonts();
        // Column 0 is a single long word (floor == ideal), column 1 is
        // many short words (ideal far above its floor).
        // Колонка 0 — одно длинное слово (граница == идеал), колонка 1 —
        // много коротких слов (идеал далеко выше границы).
        let long = run_b("AAAAAAAA");
        let short = run("a b c d e f g h i j k l m n o p");
        let rows = vec![vec![vec![long.clone()], vec![short]]];
        let usable = 100.0;
        let (col_widths, wrapped) = layout_table(&f, &rows, usable);
        let floor = f.text_width(Style::Table, &long) + 2.0 * CELL_PAD_PT;
        // The floor must survive the allocation, bit for bit.
        // Граница должна пережить раскладку в точности.
        assert!((col_widths[0] - floor).abs() < 1e-6);
        assert!(col_widths[0] < usable);
        // The whole width is still used.
        // Вся доступная ширина при этом используется.
        let total: f32 = col_widths.iter().sum();
        assert!((total - usable).abs() < 1e-4);
        // The long word fits on one visual line.
        // Длинное слово умещается в одну визуальную строку.
        assert_eq!(wrapped[0][0].len(), 1);
    }

    #[test]
    fn layout_table_squeezes_unbreakable_words_when_they_do_not_fit() {
        let f = fonts();
        // Two long single-word columns: even the floors do not fit, so
        // they are squeezed proportionally (best effort).
        // Две колонки из длинных слов: не помещаются даже границы —
        // сжимаются пропорционально (насколько возможно).
        let a = run_b("AAAAAAAAAAAAAAAA");
        let b = run("bbbbbbbbbbbbbbbbbb");
        let rows = vec![vec![vec![a.clone()], vec![b.clone()]]];
        let usable = 40.0;
        let (col_widths, _) = layout_table(&f, &rows, usable);
        let total: f32 = col_widths.iter().sum();
        assert!((total - usable).abs() < 1e-4);
        // Both floors were violated — unavoidable.
        // Обе границы сорваны — неизбежно.
        assert!(col_widths[0] < f.text_width(Style::Table, &a) + 2.0 * CELL_PAD_PT);
        assert!(col_widths[1] < f.text_width(Style::Table, &b) + 2.0 * CELL_PAD_PT);
    }

    #[test]
    fn paginate_leaves_gap_below_table() {
        let f = fonts();
        // row(15) + gap(12) = 27 fits into 30, but the next text line
        // (16) does not — it must move to a fresh page.
        // строка(15) + зазор(12) = 27 помещается в 30, но следующая
        // строка текста (16) не помещается — уходит на новую страницу.
        let blocks = vec![
            Block::Table {
                rows: vec![vec![vec![run("a")]]],
            },
            Block::Text {
                style: Style::Body,
                lines: vec![vec![run("b")]],
            },
        ];
        let pages = paginate(&blocks, &f, 100.0, 30.0);
        assert_eq!(pages.len(), 2);
        assert!(matches!(pages[0][0], PageUnit::Row { .. }));
        assert!(matches!(pages[1][0], PageUnit::Line { .. }));
    }

    #[test]
    fn paginate_keeps_text_adjacent_above_table() {
        let f = fonts();
        // No extra gap is inserted *before* a table: text(16) +
        // row(15) = 31 fits into 32 on one page.
        // Дополнительного зазора *перед* таблицей нет: текст(16) +
        // строка(15) = 31 помещается в 32 на одной странице.
        let blocks = vec![
            Block::Text {
                style: Style::Body,
                lines: vec![vec![run("a")]],
            },
            Block::Table {
                rows: vec![vec![vec![run("b")]]],
            },
        ];
        let pages = paginate(&blocks, &f, 100.0, 32.0);
        assert_eq!(pages.len(), 1);
        assert!(matches!(pages[0][0], PageUnit::Line { .. }));
        assert!(matches!(pages[0][1], PageUnit::Row { .. }));
    }

    #[test]
    fn paginate_table_at_document_end_stays_one_page() {
        let f = fonts();
        // The trailing gap after the last row must not spawn a second page.
        // Зазор после последней строки не должен рожать вторую страницу.
        let blocks = vec![Block::Table {
            rows: vec![vec![vec![run("a")]]],
        }];
        let pages = paginate(&blocks, &f, 100.0, 30.0);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].len(), 1);
    }

    #[test]
    fn paginate_bullet_list_prefixes_marker() {
        let f = fonts();
        // A non-empty bullet (ListItem) line routes through the "• " prefix
        // path; assert it still paginates as a single text line.
        // Ненулевая строка маркерного списка проходит путь с маркером "• ";
        // проверяем, что она всё ещё пагинируется как одна текстовая строка.
        let blocks = vec![Block::Text {
            style: Style::ListItem,
            lines: vec![vec![run("item")]],
        }];
        let pages = paginate(&blocks, &f, 100.0, 30.0);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].len(), 1);
        assert!(matches!(pages[0][0], PageUnit::Line { .. }));
    }

    #[test]
    fn paginate_splits_oversize_content() {
        let f = fonts();
        let blocks = vec![
            Block::Text {
                style: Style::Body,
                lines: vec![vec![run("a")]],
            },
            Block::Text {
                style: Style::Body,
                lines: vec![vec![run("b")]],
            },
            Block::Text {
                style: Style::Body,
                lines: vec![vec![run("c")]],
            },
        ];
        let pages = paginate(&blocks, &f, 100.0, 40.0); // three 16-pt lines > 40
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].len(), 2);
        assert_eq!(pages[1].len(), 1);
    }

    #[test]
    fn paginate_empty_document_is_one_empty_page() {
        let f = fonts();
        let pages = paginate(&[], &f, 100.0, 100.0);
        assert_eq!(pages.len(), 1);
        assert!(pages[0].is_empty());
    }

    #[test]
    fn paginate_rule_is_a_unit() {
        let f = fonts();
        let pages = paginate(&[Block::Rule], &f, 100.0, 100.0);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].len(), 1);
        assert!(matches!(pages[0][0], PageUnit::Rule { .. }));
    }

    #[test]
    fn paginate_row_moves_whole_to_next_page() {
        let f = fonts();
        let blocks = vec![
            Block::Text {
                style: Style::Body,
                lines: vec![vec![run("a")]],
            },
            Block::Table {
                rows: vec![vec![vec![run("b")]]],
            },
        ];
        let pages = paginate(&blocks, &f, 100.0, 20.0); // text(16) + row(15) > 20
        assert_eq!(pages.len(), 2);
        assert!(matches!(pages[0][0], PageUnit::Line { .. }));
        assert!(matches!(pages[1][0], PageUnit::Row { .. }));
    }

    #[test]
    fn paginate_tall_row_stays_on_first_page() {
        let f = fonts();
        // many words → the single row is far taller than the page, yet unsplittable
        let long = (0..30).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        let blocks = vec![Block::Table {
            rows: vec![vec![vec![run(&long)]]],
        }];
        let pages = paginate(&blocks, &f, 5.0, 30.0);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].len(), 1);
        assert!(matches!(pages[0][0], PageUnit::Row { .. }));
    }

    #[test]
    fn line_op_is_a_two_point_open_line() {
        let op = line_op(1.0, 2.0, 3.0, 4.0);
        let line = draw_line(&op);
        assert_eq!(line.points.len(), 2);
        assert!(!line.is_closed);
        assert_eq!(line.points[0].p.x.0, 1.0);
        assert_eq!(line.points[0].p.y.0, 2.0);
        assert_eq!(line.points[1].p.x.0, 3.0);
        assert_eq!(line.points[1].p.y.0, 4.0);
    }

    // The extraction helpers panic (and thus must be exercised) on a wrong
    // variant; `#[should_panic]` turns those arms into covered code.
    #[test]
    #[should_panic(expected = "expected Text")]
    fn text_block_panics_on_non_text() {
        let _ = text_block(&Block::Rule);
    }

    #[test]
    #[should_panic(expected = "expected Table")]
    fn table_block_panics_on_non_table() {
        let _ = table_block(&Block::Text {
            style: Style::Body,
            lines: vec![],
        });
    }

    #[test]
    #[should_panic(expected = "expected DrawLine")]
    fn draw_line_panics_on_non_line_op() {
        let _ = draw_line(&Op::StartTextSection);
    }

    #[test]
    fn fontset_debug_is_non_exhaustive() {
        let f = fonts();
        assert_eq!(format!("{f:?}"), "FontSet { .. }");
    }

    #[test]
    fn text_width_falls_back_for_unmapped_glyph() {
        let f = fonts();
        // A private-use-area code point is never mapped in any font file,
        // so the fallback advance (upem/2) must be used — width = size/2.
        let (size, _) = style_metrics(Style::Body);
        let w = f.text_width(Style::Body, &run("\u{E000}"));
        assert!((w - size / 2.0).abs() < 1e-6);
    }

    #[test]
    fn parse_blocks_html_comment_yields_no_blocks() {
        // HTML blocks are silently dropped by all three catch-all arms.
        assert!(parse_blocks("<!-- comment -->").is_empty());
    }

    #[test]
    fn parse_blocks_inline_html_is_stripped() {
        let blocks = parse_blocks("<b>bold</b>");
        assert_eq!(blocks.len(), 1);
        let (style, lines) = text_block(&blocks[0]);
        assert_eq!(*style, Style::Body);
        assert_eq!(lines[0].len(), 1);
        assert_eq!(lines[0][0].text, "bold");
    }

    #[test]
    fn paginate_empty_table_is_skipped() {
        let f = fonts();
        let pages = paginate(&[Block::Table { rows: vec![] }], &f, 100.0, 100.0);
        assert_eq!(pages.len(), 1);
        assert!(pages[0].is_empty());
    }

    #[test]
    fn build_page_skips_empty_text_runs() {
        let ops = page_ops(&[
            PageUnit::Line {
                style: Style::Body,
                runs: vec![run(""), run("hi")],
                top: 0.0,
            },
            PageUnit::Row {
                cells: vec![vec![vec![run("")], vec![run("x")]]],
                top: 0.0,
                col_widths: vec![50.0],
            },
        ]);
        // The empty runs emit no text items; the two non-empty ones do.
        assert_eq!(texts(&ops), 2);
        assert_eq!(draws(&ops), 4); // the row's grid only
    }

    #[test]
    fn build_page_table_cell_strike_runs_a_line() {
        let row = PageUnit::Row {
            cells: vec![vec![vec![run_s("x")]]],
            top: 0.0,
            col_widths: vec![50.0],
        };
        let ops = page_ops(&[row]);
        assert_eq!(draws(&ops), 5); // four grid lines + the strikethrough
        // the strike is drawn after the text section closes
        let end_idx = ops
            .iter()
            .position(|o| matches!(o, Op::EndTextSection))
            .unwrap();
        let dl_idx = ops.iter().rposition(|o| matches!(o, Op::DrawLine { .. })).unwrap();
        assert!(dl_idx > end_idx);
    }

    #[test]
    fn build_page_plain_text_has_no_strokes() {
        let ops = page_ops(&[PageUnit::Line {
            style: Style::Body,
            runs: vec![run("Hello")],
            top: 0.0,
        }]);
        assert_eq!(draws(&ops), 0);
        assert!(texts(&ops) >= 1);
        assert!(ops.iter().any(|o| matches!(o, Op::StartTextSection)));
        assert!(ops.iter().any(|o| matches!(o, Op::EndTextSection)));
    }

    #[test]
    fn build_page_table_emits_grid() {
        let row = PageUnit::Row {
            cells: vec![vec![vec![run("x")]]],
            top: 0.0,
            col_widths: vec![50.0],
        };
        let ops = page_ops(&[row]);
        assert_eq!(draws(&ops), 4); // one column → four border lines
        assert!(texts(&ops) >= 1);
    }

    #[test]
    fn build_page_strike_runs_get_a_line() {
        let ops = page_ops(&[PageUnit::Line {
            style: Style::Body,
            runs: vec![run_s("x")],
            top: 0.0,
        }]);
        assert_eq!(draws(&ops), 1); // exactly the strikethrough line
        assert!(texts(&ops) >= 1);
        // the strike is drawn after the text section closes
        let end_idx = ops
            .iter()
            .position(|o| matches!(o, Op::EndTextSection))
            .unwrap();
        let dl_idx = ops.iter().position(|o| matches!(o, Op::DrawLine { .. })).unwrap();
        assert!(dl_idx > end_idx);
    }

    #[test]
    fn build_page_rule_unit_is_inert() {
        let ops = page_ops(&[PageUnit::Rule { top: 0.0 }]);
        assert_eq!(draws(&ops), 0);
        assert_eq!(texts(&ops), 0);
    }

    #[test]
    fn build_page_empty_units() {
        let ops = page_ops(&[]);
        assert_eq!(draws(&ops), 0);
        assert_eq!(texts(&ops), 0);
    }

    #[test]
    fn markdown_to_pdf_renders_inline_and_tables() {
        let md = "# Title\n\n**bold** *ital* ~~str~~ `code`\n\n| A | B |\n|---|---|\n| 1 | 2 |";
        let out = markdown_to_pdf(md, Path::new("fonts"), PageSize::A4, 15.0).unwrap();
        assert!(out.starts_with(b"%PDF"));
        assert!(out.len() > 2000);
    }

    #[test]
    fn markdown_to_pdf_rejects_empty() {
        let want = "в markdown нет ренерируемого содержимого / no renderable content in the markdown";
        for md in ["", "   "] {
            let e = markdown_to_pdf(md, Path::new("fonts"), PageSize::A4, 15.0).unwrap_err();
            assert_eq!(e.status, StatusCode::BAD_REQUEST);
            assert_eq!(e.message, want);
        }
    }

    #[test]
    fn markdown_to_pdf_rejects_unrenderable_content() {
        // An HTML comment parses to zero blocks → the same 400 guard.
        let e = markdown_to_pdf("<!-- comment -->", Path::new("fonts"), PageSize::A4, 15.0)
            .unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            e.message,
            "в markdown нет ренерируемого содержимого / no renderable content in the markdown"
        );
    }

    #[test]
    fn markdown_to_pdf_clamps_margin() {
        let md = "# t\n\nhi";
        let out = markdown_to_pdf(md, Path::new("fonts"), PageSize::A4, 99999.0).unwrap();
        assert!(out.starts_with(b"%PDF"));
        let out = markdown_to_pdf(md, Path::new("fonts"), PageSize::A4, -99.0).unwrap();
        assert!(out.starts_with(b"%PDF"));
    }

    #[test]
    fn markdown_to_pdf_missing_fonts_is_internal() {
        let dir = std::env::temp_dir().join("docworks_md_missing_fonts");
        std::fs::create_dir_all(&dir).unwrap();
        let e = markdown_to_pdf("hi", &dir, PageSize::A4, 15.0).unwrap_err();
        assert_eq!(e.status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn markdown_to_pdf_invalid_font_is_internal() {
        let dir = std::env::temp_dir().join("docworks_md_bad_font");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("DejaVuSans.ttf"), b"not a font").unwrap();
        let e = markdown_to_pdf("hi", &dir, PageSize::A4, 15.0).unwrap_err();
        assert_eq!(e.status, StatusCode::INTERNAL_SERVER_ERROR);
    }
}
