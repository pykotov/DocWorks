//! Conversion of `.docx` → plain text / Markdown (offline, pure Rust).
//!
//! A `.docx` file is a ZIP archive. [`parse`] reads `word/document.xml`
//! (the document body) and `word/_rels/document.xml.rels` (link targets),
//! building the intermediate representation [`Docx`]; [`to_text`] and
//! [`to_markdown`] render it into output.
//!
//! v1 scope:
//! - headings `Heading1`–`Heading9` and `Заголовок1`–`Заголовок9`
//!   (levels 7–9 collapse to 6), `Title` (level 1);
//! - bold / italic / strikethrough text (`w:b`, `w:i`, `w:strike`);
//! - lists: bullets, and multi-level numbered lists (`w:numPr` directly
//!   or inherited from the paragraph style; `numId=0` turns numbering
//!   off; markers — `1.`, `1.1.`, … — come from `word/numbering.xml`,
//!   counters persist per `numId` and deeper levels reset on a shallower
//!   one; unknown levels fall back to the last defined);
//! - tables; nested tables are folded into the containing cell;
//! - external hyperlinks (`w:hyperlink` + target from rels);
//! - line breaks (`w:br`) and tabs (`w:tab`) — both rendered as a space.
//!
//! Ignored: `w:drawing`, `w:pict`, `mc:AlternateContent`, footnotes and
//! numbering indents. Binary `.doc` (Word 97-2003) is not supported —
//! save the document as `.docx`.
//!
//! Преобразование `.docx` → обычный текст / Markdown (офлайн, чистый Rust).
//!
//! Файл `.docx` — это ZIP-архив. [`parse`] читает `word/document.xml`
//! (тело документа) и `word/_rels/document.xml.rels` (адреса ссылок),
//! строит промежуточное представление [`Docx`]; [`to_text`] и
//! [`to_markdown`] рендерят его в вывод.
//!
//! Объём v1:
//! - заголовки `Heading1`–`Heading9` и `Заголовок1`–`Заголовок9`
//!   (уровни 7–9 сжимаются до 6), `Title` (уровень 1);
//! - жирный / курсив / зачёркнутый текст (`w:b`, `w:i`, `w:strike`);
//! - списки: маркированные и многоуровневые нумерованные (`w:numPr`
//!   напрямую или унаследованный от стиля абзаца; `numId=0` отключает
//!   нумерацию; маркеры `1.`, `1.1.`, … — из `word/numbering.xml`,
//!   счётчики живут на `numId`, более глубокий уровень сбрасывается при
//!   увеличении более мелкого; неизвестный уровень — как последний
//!   определённый);
//! - таблицы; вложенные таблицы сворачиваются в содержащую ячейку;
//! - внешние гиперссылки (`w:hyperlink` + цель из rels);
//! - переносы строк (`w:br`) и табуляции (`w:tab`) — оба рендерятся пробелом.
//!
//! Игнорируются: `w:drawing`, `w:pict`, `mc:AlternateContent`, сноски и
//! отступы нумерации. Бинарные `.doc` (Word 97-2003) не поддерживаются —
//! документ нужно сохранить как `.docx`.

use std::collections::BTreeMap;
use std::io::Cursor;

use quick_xml::escape;
use quick_xml::events::Event;
use quick_xml::Reader;
use zip::ZipArchive;

use crate::error::ApiError;

/// Intermediate representation of a parsed `.docx` document.
///
/// Промежуточное представление разобранного документа `.docx`.
#[derive(Debug, Clone, PartialEq)]
pub struct Docx {
    pub blocks: Vec<Block>,
    /// List definitions: `numId` → level definitions indexed by `ilvl`
    /// (from `word/numbering.xml`; empty if the file is absent).
    ///
    /// Определения списков: `numId` → уровни по индексу `ilvl`
    /// (из `word/numbering.xml`; пусто, если файла нет).
    pub numbering: BTreeMap<u32, Vec<LevelFmt>>,
}

/// The definition of one list level: the number format and the marker
/// template with `%1`–`%9` placeholders.
///
/// Описание одного уровня списка: формат нумерации и шаблон маркера
/// с плейсхолдерами `%1`–`%9`.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelFmt {
    /// The `w:numFmt` value (`decimal`, `bullet`, `lowerLetter`, …).
    ///
    /// Значение `w:numFmt` (`decimal`, `bullet`, `lowerLetter`, …).
    pub num_fmt: String,
    /// The `w:lvlText` template (`%1.`, `%1.%2.`, …); empty for bullets.
    ///
    /// Шаблон `w:lvlText` (`%1.`, `%1.%2.`, …); пустой для маркеров.
    pub lvl_text: String,
}

/// A body block: a paragraph or a table.
///
/// Блок тела документа: абзац или таблица.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Para(Para),
    Table(Table),
}

/// A paragraph: optional heading level, optional list membership and
/// inline content.
///
/// Абзац: необязательный уровень заголовка, необязательная привязка к
/// списку и инлайн-содержимое.
#[derive(Debug, Clone, PartialEq)]
pub struct Para {
    /// Heading level 1–6, or 0 for a regular paragraph.
    ///
    /// Уровень заголовка 1–6, либо 0 для обычного абзаца.
    pub level: u8,
    /// `Some((numId, ilvl))` when the paragraph is a list item; the
    /// marker is resolved at render time from [`Docx::numbering`].
    ///
    /// `Some((numId, ilvl))`, если абзац — пункт списка; маркер
    /// вычисляется при рендере по [`Docx::numbering`].
    pub list: Option<(u32, usize)>,
    pub inlines: Vec<Inline>,
}

/// A table with at least one row (empty tables are dropped while building).
///
/// Таблица с хотя бы одной строкой (пустые таблицы отбрасываются при сборке).
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub rows: Vec<Vec<Cell>>,
}

/// One table cell — a single line of inline content.
///
/// Одна ячейка таблицы — одна строка инлайн-содержимого.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub inlines: Vec<Inline>,
}

/// Inline content: styled text, a line break, or a tab.
///
/// Инлайн-содержимое: текст с оформлением, перенос строки или табуляция.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    Text(Text),
    Br,
    Tab,
}

/// A text fragment with inline styling and an optional hyperlink.
///
/// Фрагмент текста с инлайн-оформлением и необязательной гиперссылкой.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// The external hyperlink this fragment belongs to, if any.
    ///
    /// Внешняя гиперссылка, к которой относится фрагмент (если есть).
    pub url: Option<String>,
}

impl Text {
    fn plain(text: impl Into<String>) -> Text {
        Text {
            text: text.into(),
            bold: false,
            italic: false,
            strike: false,
            url: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Parses `.docx` bytes into the intermediate representation.
///
/// Разбирает байты `.docx` в промежуточное представление.
pub fn parse(bytes: &[u8]) -> Result<Docx, ApiError> {
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(ApiError::unsupported_media(
            "данные должны быть файлом .docx (ожидается заголовок ZIP); бинарные .doc (Word 97-2003) не поддерживаются — сохраните документ как .docx / data must be a .docx file (ZIP header expected); binary .doc (Word 97-2003) is not supported — save the document as .docx",
        ));
    }

    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| ApiError::unsupported_media("неверный файл .docx (не удалось прочитать ZIP-архив) / invalid .docx file (could not read the ZIP archive"))?;

    let doc_xml = read_entry(&mut archive, "word/document.xml")
        .map_err(|_| ApiError::unsupported_media("неверный файл .docx (нет 'word/document.xml') / invalid .docx file (no 'word/document.xml')"))?;

    let rels = match read_entry(&mut archive, "word/_rels/document.xml.rels") {
        Ok(rels_xml) => parse_rels(&rels_xml),
        // No rels — links are rendered as plain text.
        // Нет rels — ссылки рендерятся как обычный текст.
        Err(_) => BTreeMap::new(),
    };

    let numbering = match read_entry(&mut archive, "word/numbering.xml") {
        Ok(xml) => parse_numbering(&xml),
        // No numbering.xml — list items fall back to bullets.
        // Нет numbering.xml — пункты списка рендерятся маркерами.
        Err(_) => BTreeMap::new(),
    };

    let style_num = match read_entry(&mut archive, "word/styles.xml") {
        Ok(xml) => parse_style_numbering(&xml),
        // No styles.xml — only direct `w:numPr` can mark a list item.
        // Нет styles.xml — списком помечает только прямой `w:numPr`.
        Err(_) => BTreeMap::new(),
    };

    let root = parse_xml(&doc_xml)?;
    Ok(build_docx(&root, &rels, &numbering, &style_num))
}

fn read_entry(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<Vec<u8>, ApiError> {
    let mut entry = archive
        .by_name(name)
        .map_err(|_| ApiError::unsupported_media("неверный файл .docx (нет записи в архиве) / invalid .docx file (archive entry not found)"))?;
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut entry, &mut buf)
        .map(|_| buf)
        .map_err(|e| ApiError::internal(format!("не удалось прочитать '{name}': {e} / failed to read '{name}': {e}")))
}

/// Parses `word/_rels/document.xml.rels` into `Id` → external URL.
///
/// Only relationships with `TargetMode="External"` are kept; the rest
/// (internal anchors, missing targets) are dropped and the link is
/// rendered as plain text. Missing or corrupt rels is not an error.
///
/// Разбирает `word/_rels/document.xml.rels` в `Id` → внешний URL.
///
/// Оставляются только отношения с `TargetMode="External"`; остальные
/// (внутренние якоря, отсутствующие цели) отбрасываются, и ссылка
/// рендерится как обычный текст. Отсутствие или повреждение rels —
/// не ошибка.
fn parse_rels(xml: &[u8]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(root) = parse_xml(xml) else {
        return out;
    };
    for rel in root
        .children
        .iter()
        .filter_map(|n| match n {
            Node::Elem(e) if e.tag == "Relationship" => Some(e),
            _ => None,
        })
    {
        let id = rel.attr("Id").unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let external = rel.attr("TargetMode") == Some("External");
        if let Some(target) = rel.attr("Target").filter(|t| !t.is_empty()) {
            if external {
                out.insert(id.to_string(), target.to_string());
            }
        }
    }
    out
}

/// Parses `word/numbering.xml` into `numId` → level definitions indexed
/// by `ilvl`.
///
/// `w:abstractNum` elements define the levels (`w:lvl` with `w:numFmt`
/// and `w:lvlText`); `w:num` elements map a concrete `w:numId` to an
/// `w:abstractNumId`. Unknown formats and absent levels are kept as-is
/// (renderers fall back to a bullet). Missing or corrupt numbering is
/// not an error.
///
/// Разбирает `word/numbering.xml` в `numId` → определения уровней по
/// индексу `ilvl`.
///
/// Элементы `w:abstractNum` описывают уровни (`w:lvl` с `w:numFmt` и
/// `w:lvlText`); элементы `w:num` связывают конкретный `w:numId` с
/// `w:abstractNumId`. Неизвестные форматы и отсутствующие уровни
/// сохраняются как есть (рендереры откатываются на маркер). Отсутствие
/// или повреждение нумерации — не ошибка.
fn parse_numbering(xml: &[u8]) -> BTreeMap<u32, Vec<LevelFmt>> {
    let mut out = BTreeMap::new();
    let Ok(root) = parse_xml(xml) else {
        return out;
    };

    // abstractNumId → level definitions (sorted by ilvl).
    // abstractNumId → определения уровней (отсортированы по ilvl).
    let mut abstracts: BTreeMap<u32, Vec<LevelFmt>> = BTreeMap::new();
    for node in &root.children {
        let Node::Elem(e) = node else {
            continue;
        };
        if e.tag != "abstractNum" {
            continue;
        }
        let Ok(id) = e.attr("abstractNumId").unwrap_or_default().parse() else {
            continue;
        };
        let mut levels: Vec<(usize, LevelFmt)> = Vec::new();
        for l in &e.children {
            let Node::Elem(le) = l else {
                continue;
            };
            if le.tag != "lvl" {
                continue;
            }
            let ilvl = le
                .attr("ilvl")
                .unwrap_or_default()
                .parse()
                .unwrap_or(0);
            let num_fmt = le
                .child("numFmt")
                .and_then(|x| x.attr("val"))
                .unwrap_or("bullet")
                .to_string();
            let lvl_text = le
                .child("lvlText")
                .and_then(|x| x.attr("val"))
                .unwrap_or_default()
                .to_string();
            levels.push((ilvl, LevelFmt { num_fmt, lvl_text }));
        }
        levels.sort_by_key(|(ilvl, _)| *ilvl);
        abstracts.insert(id, levels.into_iter().map(|(_, f)| f).collect());
    }

    // numId → abstractNumId → the level definitions.
    // numId → abstractNumId → определения уровней.
    for node in &root.children {
        let Node::Elem(e) = node else {
            continue;
        };
        if e.tag != "num" {
            continue;
        }
        let Ok(num_id) = e.attr("numId").unwrap_or_default().parse() else {
            continue;
        };
        let Ok(abs_id) = e
            .child("abstractNumId")
            .and_then(|x| x.attr("val"))
            .unwrap_or_default()
            .parse()
        else {
            continue;
        };
        if let Some(levels) = abstracts.get(&abs_id) {
            out.insert(num_id, levels.clone());
        }
    }
    out
}

/// Parses `word/styles.xml` into `styleId` → `(numId, ilvl)`, resolving
/// the `w:basedOn` chain (a style inherits its numbering from its base).
///
/// Styles without any numbering in their chain are absent from the map.
/// Missing or corrupt styles is not an error.
///
/// Разбирает `word/styles.xml` в `styleId` → `(numId, ilvl)`, разрешая
/// цепочку `w:basedOn` (стиль наследует нумерацию от базового).
///
/// Стили без нумерации по всей цепочке в карту не попадают. Отсутствие
/// или повреждение стилей — не ошибка.
fn parse_style_numbering(xml: &[u8]) -> BTreeMap<String, (u32, usize)> {
    let mut out = BTreeMap::new();
    let Ok(root) = parse_xml(xml) else {
        return out;
    };

    // styleId → (own numbering, basedOn styleId).
    // styleId → (собственная нумерация, styleId базового стиля).
    let mut info: BTreeMap<String, (Option<(u32, usize)>, Option<String>)> = BTreeMap::new();
    for node in &root.children {
        let Node::Elem(e) = node else {
            continue;
        };
        if e.tag != "style" {
            continue;
        }
        let Some(id) = e.attr("styleId").filter(|s| !s.is_empty()) else {
            continue;
        };
        let num_pr = e.child("pPr").and_then(|p| p.child("numPr"));
        let num = num_pr
            .and_then(|n| n.child("numId"))
            .and_then(|x| x.attr("val"))
            .and_then(|v| v.parse().ok());
        let ilvl = num_pr
            .and_then(|n| n.child("ilvl"))
            .and_then(|x| x.attr("val"))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let own = num.map(|n| (n, ilvl));
        let base = e
            .child("basedOn")
            .and_then(|x| x.attr("val"))
            .map(String::from);
        info.insert(id.to_string(), (own, base));
    }

    // Resolve the basedOn chain for every style (bounded to guard
    // against a cycle).
    // Разрешаем цепочку basedOn для каждого стиля (с ограничением от
    // циклических ссылок).
    for id in info.keys() {
        let mut cur = Some(id.clone());
        let mut guard = 0;
        while let Some(c) = cur {
            guard += 1;
            if guard > 128 {
                break;
            }
            let (own, base) = match info.get(&c) {
                Some(v) => v,
                None => break,
            };
            if let Some(v) = own {
                out.insert(id.clone(), *v);
                break;
            }
            cur = base.clone();
        }
    }
    out
}

// ---------------------------------------------------------------------------
// XML tree (quick-xml)
// ---------------------------------------------------------------------------

/// One element of a parsed XML tree (local tag name, attributes,
/// child nodes).
///
/// Один элемент разобранного XML-дерева (имя локального тега, атрибуты,
/// дочерние узлы).
#[derive(Debug)]
pub(crate) struct Elem {
    pub(crate) tag: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) children: Vec<Node>,
}

/// A child node of an element: text or a nested element.
///
/// Дочерний узел элемента: текст или вложенный элемент.
#[derive(Debug)]
pub(crate) enum Node {
    Text(String),
    Elem(Elem),
}

impl Elem {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn child(&self, name: &str) -> Option<&Elem> {
        self.children.iter().find_map(|n| match n {
            Node::Elem(e) if e.tag == name => Some(e),
            _ => None,
        })
    }
}

/// Parses an XML document into a tree of elements rooted at the first element.
///
/// Only well-formedness matters: entity references are decoded, CDATA counts
/// as text, and self-closing tags become leaves.
///
/// Разбирает XML-документ в дерево элементов, коренящееся в первом элементе.
///
/// Важна только формальная корректность: ссылки на сущности декодируются,
/// CDATA считается текстом, самозакрывающиеся теги становятся листьями.
pub(crate) fn parse_xml(xml: &[u8]) -> Result<Elem, ApiError> {
    let mut reader = Reader::from_reader(xml);
    reader.config_mut().trim_text(false);
    // Mismatched closing tags are tracked by us — for a clearer error.
    // Несовпадение закрывающих тегов отслеживаем сами — для более понятной ошибки.
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::new();
    read_element(&mut reader, &mut buf)
}

/// Finds the next opening tag (skipping declarations, comments and text)
/// and builds the element starting from it.
///
/// Ищет следующий открывающий тег (пропуская декларации, комментарии и
/// текст) и строит элемент, начиная с него.
fn read_element(reader: &mut Reader<&[u8]>, buf: &mut Vec<u8>) -> Result<Elem, ApiError> {
    let start = loop {
        match read_event(reader, buf)? {
            Event::Start(e) => break e,
            Event::Eof => {
                return Err(ApiError::bad_request(
                    "неожиданный конец document.xml / unexpected end of document.xml",
                ))
            }
            // Allowed before an element: declarations, comments, text.
            // Допустимо перед элементом: декларации, комментарии, текст.
            _ => {}
        }
    };
    let mut elem = make_elem(&start)?;
    build_children(reader, buf, &mut elem)?;
    Ok(elem)
}

/// Reads the child nodes of `elem` until the matching `Event::End` is met.
///
/// Читает дочерние узлы `elem`, пока не встретит подходящий `Event::End`.
fn build_children(
    reader: &mut Reader<&[u8]>,
    buf: &mut Vec<u8>,
    elem: &mut Elem,
) -> Result<(), ApiError> {
    loop {
        match read_event(reader, buf)? {
            Event::Text(t) => {
                // Entity references arrive as separate GeneralRef events,
                // and a "bare" `&` is a parse error, so node text never
                // contains escape sequences — decoding cannot fail.
                // Ссылки на сущности приходят отдельными событиями GeneralRef,
                // а «голый» `&` — ошибка разбора, поэтому текст в узле не
                // содержит escape-последовательностей — декодирование не
                // может упасть.
                let s =
                    escape::unescape(t.as_ref())
                        .expect("node text without entity references decodes without errors");
                elem.children.push(Node::Text(s.into_owned()));
            }
            Event::CData(c) => elem.children.push(Node::Text(String::from(c.as_ref()))),
            Event::GeneralRef(r) => {
                // Entity references (`&amp;`, `&#10;`, …) arrive as separate
                // events; decode them into a character and store as text.
                // Ссылки на сущности (`&amp;`, `&#10;`, …) приходят отдельными
                // событиями; переводим их в символ и храним как текст.
                let raw = format!("&{};", r.as_ref());
                let s = escape::unescape(raw.as_str()).map_err(|e| {
                    ApiError::bad_request(format!("некорректная XML-сущность в document.xml: {e} / malformed XML entity in document.xml: {e}"))
                })?;
                elem.children.push(Node::Text(s.into_owned()));
            }
            Event::Start(e) => {
                let mut child = make_elem(&e)?;
                build_children(reader, buf, &mut child)?;
                elem.children.push(Node::Elem(child));
            }
            Event::Empty(e) => elem.children.push(Node::Elem(make_elem(&e)?)),
            Event::End(end) => {
                let name = String::from(end.local_name().as_ref());
                if name == elem.tag {
                    return Ok(());
                }
                return Err(ApiError::bad_request(format!(
                    "несовпадающий закрывающий тег '{name}' в document.xml / mismatched closing tag '{name}' in document.xml"
                )));
            }
            Event::Eof => {
                return Err(ApiError::bad_request(
                    "неожиданный конец document.xml / unexpected end of document.xml",
                ))
            }
            // Comments, processing directives — not important here.
            // Комментарии, директивы обработки — здесь не важны.
            _ => {}
        }
    }
}

fn read_event<'b>(reader: &mut Reader<&[u8]>, buf: &'b mut Vec<u8>) -> Result<Event<'b>, ApiError> {
    reader
        .read_event_into(buf)
        .map_err(|e| ApiError::bad_request(format!("не удалось разобрать document.xml: {e} / failed to parse document.xml: {e}")))
}

fn make_elem(e: &quick_xml::events::BytesStart) -> Result<Elem, ApiError> {
    Ok(Elem {
        tag: String::from(e.local_name().as_ref()),
        attrs: e
            .attributes()
            .map(|a| {
                let a = a.map_err(|e| {
                    ApiError::bad_request(format!(
                        "не удалось разобрать атрибут в document.xml: {e} / failed to parse an attribute in document.xml: {e}"
                    ))
                })?;
                Ok((
                    String::from(a.key.local_name().as_ref()),
                    // Attribute values arrive in escaped form; decode them
                    // carefully, falling back to the raw value for unknown
                    // entities.
                    // Значения атрибутов приходят в escape-форме; декодируем
                    // аккуратно, откатываясь к исходному значению для
                    // неизвестных сущностей.
                    match escape::unescape(a.value.as_ref()) {
                        Ok(v) => v.into_owned(),
                        Err(_) => a.value.as_ref().to_owned(),
                    },
                ))
            })
            .collect::<Result<Vec<_>, ApiError>>()?,
        children: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// IR building
// ---------------------------------------------------------------------------

/// Builds the document IR from the parsed `w:document` tree.
///
/// Body child nodes that are neither `w:p` nor `w:tbl` (sections,
/// bookmarks, `mc:AlternateContent`, …) are dropped; empty paragraphs
/// and empty tables are filtered out.
///
/// Строит IR документа из разобранного дерева `w:document`.
///
/// Дочерние узлы тела, не являющиеся `w:p` или `w:tbl` (секции, закладки,
/// `mc:AlternateContent`, …), отбрасываются; пустые абзацы и пустые
/// таблицы фильтруются.
fn build_docx(
    root: &Elem,
    rels: &BTreeMap<String, String>,
    numbering: &BTreeMap<u32, Vec<LevelFmt>>,
    style_num: &BTreeMap<String, (u32, usize)>,
) -> Docx {
    let body = root.child("body").unwrap_or(root);
    let mut blocks = Vec::new();
    for node in &body.children {
        match node {
            Node::Elem(e) if e.tag == "p" => {
                let para = build_para(e, rels, style_num);
                if inline_text(&para.inlines).trim().is_empty() {
                    // Skip empty lines.
                    // Пропускаем пустые строки.
                    continue;
                }
                blocks.push(Block::Para(para));
            }
            Node::Elem(e) if e.tag == "tbl" => {
                if let Some(tbl) = build_table(e, rels) {
                    blocks.push(Block::Table(tbl));
                }
            }
            _ => {}
        }
    }
    Docx {
        blocks,
        numbering: numbering.clone(),
    }
}

/// Maps a `w:pStyle` value to a heading level (1–6), if it specifies one.
///
/// Приводит значение `w:pStyle` к уровню заголовка (1–6), если оно
/// задаёт уровень.
fn heading_level(style: &str) -> Option<u8> {
    let s = style.trim();
    if s == "Title" {
        return Some(1);
    }
    let rest = s
        .strip_prefix("Heading")
        .or_else(|| s.strip_prefix("Заголовок"))?;
    let n: u32 = rest.parse().ok()?;
    (1..=9).contains(&n).then(|| (n.min(6)) as u8)
}

/// Reads a run property flag (`w:b` / `w:i` / `w:strike`) from `w:rPr`.
///
/// An element without `w:val` means "on"; an explicit `w:val` of `0`,
/// `false` or `none` means "off".
///
/// Читает флаг свойства прогона (`w:b` / `w:i` / `w:strike`) из `w:rPr`.
///
/// Элемент без `w:val` означает «включено»; явное `w:val` со значением
/// `0`, `false` или `none` — «выключено».
fn style_flag(rpr: Option<&Elem>, tag: &str) -> bool {
    match rpr.and_then(|e| e.child(tag)) {
        Some(el) => match el.attr("val") {
            Some(v) => !matches!(v, "0" | "false" | "none"),
            None => true,
        },
        None => false,
    }
}

fn build_para(
    p: &Elem,
    rels: &BTreeMap<String, String>,
    style_num: &BTreeMap<String, (u32, usize)>,
) -> Para {
    let mut level = 0u8;
    // The paragraph style may carry numbering (the `basedOn` chain was
    // already resolved by `parse_style_numbering`).
    // Стиль абзаца может задавать нумерацию (цепочка `basedOn` уже
    // разрешена в `parse_style_numbering`).
    let mut list: Option<(u32, usize)> = None;
    if let Some(p_pr) = p.child("pPr") {
        if let Some(style) = p_pr.child("pStyle").and_then(|e| e.attr("val")) {
            level = heading_level(style).unwrap_or(0);
            if let Some(v) = style_num.get(style.trim()) {
                list = Some(*v);
            }
        }
        // A direct `w:numPr` overrides the style's numbering; `numId=0`
        // turns numbering off; without `w:numId` the style's value
        // (if any) stays.
        // Прямой `w:numPr` переопределяет нумерацию стиля; `numId=0`
        // отключает нумерацию; без `w:numId` сохраняется значение
        // стиля (если есть).
        if let Some(num_pr) = p_pr.child("numPr") {
            match num_pr
                .child("numId")
                .and_then(|e| e.attr("val"))
                .and_then(|v| v.parse().ok())
            {
                Some(0) => list = None,
                Some(id) => list = Some((id, ilvl_of(num_pr))),
                None => {}
            }
        }
    }
    let mut inlines = Vec::new();
    collect_inlines(p, None, rels, &mut inlines);
    coalesce(&mut inlines);
    Para {
        level,
        list,
        inlines,
    }
}

/// Reads the `w:ilvl` value from a `w:numPr` element (default 0).
///
/// Читает значение `w:ilvl` из элемента `w:numPr` (по умолчанию 0).
fn ilvl_of(num_pr: &Elem) -> usize {
    num_pr
        .child("ilvl")
        .and_then(|e| e.attr("val"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// Collects the inlines of a table cell: paragraphs are kept as separate
/// parts (nested tables are folded into their cells), and the parts are
/// joined by a single space.
///
/// Собирает инлайны ячейки `w:tc`: абзацы сохраняются как отдельные
/// части (вложенные таблицы сворачиваются в свои ячейки), а части
/// склеиваются одним пробелом.
fn build_cell(tc: &Elem, rels: &BTreeMap<String, String>) -> Cell {
    let mut parts: Vec<Vec<Inline>> = Vec::new();
    for node in &tc.children {
        match node {
            Node::Elem(p) if p.tag == "p" => {
                let mut inlines = Vec::new();
                collect_inlines(p, None, rels, &mut inlines);
                coalesce(&mut inlines);
                if !inline_text(&inlines).trim().is_empty() {
                    parts.push(inlines);
                }
            }
            Node::Elem(t) if t.tag == "tbl" => {
                if let Some(nested) = build_table(t, rels) {
                    for row in &nested.rows {
                        for cell in row {
                            if !inline_text(&cell.inlines).trim().is_empty() {
                                parts.push(cell.inlines.clone());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut inlines = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            inlines.push(Inline::Text(Text::plain(" ")));
        }
        inlines.extend(part);
    }
    Cell { inlines }
}

/// Builds a table: `w:tr` → row, `w:tc` → cell. Tables without rows or
/// with all cells empty are dropped (`None`).
///
/// Строит таблицу: `w:tr` → строка, `w:tc` → ячейка. Таблицы без строк
/// или со всеми пустыми ячейками отбрасываются (`None`).
fn build_table(tbl: &Elem, rels: &BTreeMap<String, String>) -> Option<Table> {
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    for node in &tbl.children {
        let Node::Elem(tr) = node else {
            continue;
        };
        if tr.tag != "tr" {
            continue;
        }
        let mut cells = Vec::new();
        for cell_node in &tr.children {
            let Node::Elem(tc) = cell_node else {
                continue;
            };
            if tc.tag == "tc" {
                cells.push(build_cell(tc, rels));
            }
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
    }
    if rows.is_empty() {
        return None;
    }
    let any_content = rows.iter().any(|row| {
        row.iter()
            .any(|c| !inline_text(&c.inlines).trim().is_empty())
    });
    any_content.then_some(Table { rows })
}

/// Walks an element's child nodes, collecting inlines and passing through
/// `w:hyperlink` wrappers (resolves the link target via `rels`).
///
/// Проходит по дочерним узлам элемента, собирая инлайны и проходя через
/// обёртки `w:hyperlink` (разрешает цель ссылки через `rels`).
fn collect_inlines(
    e: &Elem,
    url: Option<String>,
    rels: &BTreeMap<String, String>,
    out: &mut Vec<Inline>,
) {
    for node in &e.children {
        match node {
            Node::Elem(child) if child.tag == "r" => collect_run(child, &url, out),
            Node::Elem(child) if child.tag == "hyperlink" => {
                let link_url = child
                    .attr("id")
                    .and_then(|id| rels.get(id))
                    .cloned()
                    .or_else(|| url.clone());
                collect_inlines(child, link_url, rels, out);
            }
            Node::Elem(child) if child.tag == "t" => {
                // A standalone w:t outside a run (rare, but legal).
                // Самостоятельный w:t вне прогона (редко, но допустимо).
                out.push(Inline::Text(Text::plain(text_of(child))));
            }
            Node::Elem(child) if child.tag == "br" => out.push(Inline::Br),
            Node::Elem(child) if child.tag == "tab" => out.push(Inline::Tab),
            // w:drawing, w:pict, w:smartTag, sectPr… — v1: ignored.
            // w:drawing, w:pict, w:smartTag, sectPr… — v1: игнорируем.
            _ => {}
        }
    }
}

/// Collects the inlines of one `w:r` run together with its properties.
///
/// Собирает инлайны одного прогона `w:r` вместе с его свойствами.
fn collect_run(r: &Elem, url: &Option<String>, out: &mut Vec<Inline>) {
    let rpr = r.child("rPr");
    let bold = style_flag(rpr.as_deref(), "b");
    let italic = style_flag(rpr.as_deref(), "i");
    let strike = style_flag(rpr.as_deref(), "strike");
    for node in &r.children {
        match node {
            Node::Elem(child) if child.tag == "t" => out.push(Inline::Text(Text {
                text: text_of(child),
                bold,
                italic,
                strike,
                url: url.clone(),
            })),
            Node::Elem(child) if child.tag == "br" => out.push(Inline::Br),
            Node::Elem(child) if child.tag == "tab" => out.push(Inline::Tab),
            // w:drawing, w:pict, footnoteReference — v1: ignored.
            // w:drawing, w:pict, footnoteReference — v1: игнорируем.
            _ => {}
        }
    }
}

/// Joins all text child nodes of a `w:t` element.
///
/// Склеивает все дочерние текстовые узлы элемента `w:t`.
fn text_of(t: &Elem) -> String {
    let mut s = String::new();
    for node in &t.children {
        if let Node::Text(x) = node {
            s.push_str(x);
        }
    }
    s
}

/// Merges adjacent text runs with identical styling and hyperlink, so the
/// renderers emit one formatted fragment instead of several.
///
/// Склеивает соседние текстовые прогоны с одинаковым оформлением и
/// гиперссылкой, чтобы рендереры выдали один отформатированный фрагмент,
/// а не несколько.
fn coalesce(inlines: &mut Vec<Inline>) {
    let mut out = Vec::with_capacity(inlines.len());
    for it in inlines.drain(..) {
        let should_merge = match (&it, out.last()) {
            (Inline::Text(t), Some(Inline::Text(prev))) => {
                prev.bold == t.bold
                    && prev.italic == t.italic
                    && prev.strike == t.strike
                    && prev.url == t.url
            }
            _ => false,
        };
        if should_merge {
            if let (Inline::Text(t), Some(Inline::Text(prev))) = (it, out.last_mut()) {
                prev.text.push_str(&t.text);
            }
        } else {
            out.push(it);
        }
    }
    *inlines = out;
}

/// Converts inlines into a flat string (Br/Tab → space), ignoring styling.
///
/// Преобразует инлайны в плоскую строку (Br/Tab → пробел), игнорируя
/// оформление.
fn inline_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for it in inlines {
        match it {
            Inline::Text(t) => out.push_str(&t.text),
            Inline::Br | Inline::Tab => out.push(' '),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// Renders the document as plain text.
///
/// Paragraphs are joined with a single newline; list items get a marker
/// prefix — `• ` for bullets, the computed label (`1.`, `1.1.` …) for
/// numbered lists; table rows are joined with tabs; links are rendered
/// as `[text](url)`.
///
/// Рендерит документ как обычный текст.
///
/// Абзацы склеиваются одиночным переводом строки; пункты списка
/// получают префикс-маркер — `• ` для маркеров, вычисленный номер
/// (`1.`, `1.1.` …) для нумерованных; строки таблицы склеиваются
/// табуляцией; ссылки рендерятся как `[text](url)`.
pub fn to_text(doc: &Docx) -> String {
    let mut out = String::new();
    let mut counters: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    for (i, block) in doc.blocks.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        match block {
            Block::Para(p) => {
                let text = render_inlines_text(&p.inlines);
                if let Some((num_id, lvl)) = p.list {
                    out.push_str(list_marker(doc, num_id, lvl, &mut counters).as_deref().unwrap_or("•"));
                    out.push(' ');
                }
                out.push_str(&text);
            }
            Block::Table(t) => {
                for (ri, row) in t.rows.iter().enumerate() {
                    if ri > 0 {
                        out.push('\n');
                    }
                    let mut line = String::new();
                    for (ci, cell) in row.iter().enumerate() {
                        if ci > 0 {
                            line.push('\t');
                        }
                        line.push_str(&render_inlines_text(&cell.inlines));
                    }
                    out.push_str(&line);
                }
            }
        }
    }
    out
}

/// Renders the document as Markdown.
///
/// Headings — `#` (level 1–6), list items — the `- ` prefix (bullets) or
/// the computed label (`1.`, `1.1.` …) for numbered lists,
/// bold/italic/strikethrough — the `**`/`*`/`~~` markers (italic is the
/// innermost), links — `[text](url)`, tables — pipe syntax with a
/// separator row. Markdown special characters inside text are escaped
/// with a backslash.
///
/// Рендерит документ как Markdown.
///
/// Заголовки — `#` (уровень 1–6), пункты списка — префикс `- `
/// (маркеры) или вычисленный номер (`1.`, `1.1.` …) для нумерованных
/// списков, жирный/курсив/зачёркнутый — маркеры `**`/`*`/`~~` (курсив —
/// самый внутренний), ссылки — `[text](url)`, таблицы — pipe-синтаксис с
/// строкой разделителя. Специальные символы Markdown внутри текста
/// экранируются обратным слешем.
pub fn to_markdown(doc: &Docx) -> String {
    let mut out = String::new();
    let mut counters: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    for (i, block) in doc.blocks.iter().enumerate() {
        if i > 0 {
            out.push_str("\n\n");
        }
        match block {
            Block::Para(p) => {
                let text = render_inlines_md(&p.inlines);
                match p.level {
                    0 => {
                        if let Some((num_id, lvl)) = p.list {
                            out.push_str(list_marker(doc, num_id, lvl, &mut counters).as_deref().unwrap_or("-"));
                            out.push(' ');
                        }
                        out.push_str(&text);
                    }
                    lvl => {
                        out.push_str(&"#".repeat(lvl as usize));
                        out.push(' ');
                        out.push_str(&text);
                    }
                }
            }
            Block::Table(t) => {
                let mut lines = Vec::with_capacity(t.rows.len() * 2);
                for (ri, row) in t.rows.iter().enumerate() {
                    let mut line = String::from("|");
                    for cell in row {
                        line.push(' ');
                        line.push_str(&escape_md_cell(&render_inlines_md(&cell.inlines)));
                        line.push_str(" |");
                    }
                    lines.push(line);
                    if ri == 0 {
                        let mut sep = String::from("|");
                        for _ in row {
                            sep.push_str(" --- |");
                        }
                        lines.push(sep);
                    }
                }
                out.push_str(&lines.join("\n"));
            }
        }
    }
    out.push('\n');
    out
}

/// Resolves the label of a numbered-list item and advances the counters
/// for its `numId`.
///
/// `counters` persist across the whole document; when a level is
/// advanced, all deeper counters of the same `numId` are reset. The
/// label is the level's `w:lvlText` template with the `%1`–`%9`
/// placeholders replaced by the formatted counter values.
///
/// Returns `None` for bullets and for `numId`s without a level
/// definition — the renderer then falls back to its own bullet marker
/// (`•` / `-`).
///
/// Вычисляет метку пункта нумерованного списка и продвигает счётчики
/// его `numId`.
///
/// `counters` живут на весь документ; при увеличении уровня более
/// глубокие счётчики того же `numId` сбрасываются. Метка — шаблон
/// `w:lvlText` уровня с заменой плейсхолдеров `%1`–`%9` на
/// отформатированные значения счётчиков.
///
/// Возвращает `None` для маркеров и для `numId` без определения уровня
/// — рендерер подставляет тогда свой маркер (`•` / `-`).
fn list_marker(
    doc: &Docx,
    num_id: u32,
    level: usize,
    counters: &mut BTreeMap<u32, Vec<u64>>,
) -> Option<String> {
    let levels = doc.numbering.get(&num_id)?;
    if levels.is_empty() {
        return None;
    }
    let lvl = level.min(levels.len() - 1);
    let fmt = &levels[lvl];
    if fmt.num_fmt == "bullet" || fmt.lvl_text.is_empty() {
        return None;
    }
    let ctrs = counters.entry(num_id).or_insert_with(|| vec![0; 9]);
    ctrs[lvl] += 1;
    for deeper in (lvl + 1)..9 {
        ctrs[deeper] = 0;
    }
    let mut label = String::new();
    let mut chars = fmt.lvl_text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            if let Some(&d @ ('1'..='9')) = chars.peek() {
                chars.next();
                let n = (d as usize) - ('1' as usize);
                label.push_str(&fmt_value(&fmt.num_fmt, ctrs[n]));
            } else {
                label.push('%');
            }
        } else {
            label.push(c);
        }
    }
    Some(label)
}

/// Formats a counter value according to the level's `w:numFmt`
/// (`lowerLetter`, `upperLetter`, `lowerRoman`, `upperRoman`;
/// everything else — a plain decimal number).
///
/// Форматирует значение счётчика по `w:numFmt` уровня (`lowerLetter`,
/// `upperLetter`, `lowerRoman`, `upperRoman`; остальное — обычное
/// десятичное число).
fn fmt_value(num_fmt: &str, value: u64) -> String {
    match num_fmt {
        "lowerLetter" => letter(value, 'a'),
        "upperLetter" => letter(value, 'A'),
        "lowerRoman" => roman(value, true),
        "upperRoman" => roman(value, false),
        _ => value.to_string(),
    }
}

/// Excel-like base-26 naming: 1 → `a`, 26 → `z`, 27 → `aa`.
///
/// Именование как в Excel: 1 → `a`, 26 → `z`, 27 → `aa`.
fn letter(n: u64, base: char) -> String {
    let mut out = String::new();
    let mut n = n;
    while n > 0 {
        n -= 1;
        out.insert(0, (base as u8 + (n % 26) as u8) as char);
        n /= 26;
    }
    if out.is_empty() {
        out.push(base);
    }
    out
}

/// A Roman numeral in upper or lower case (1 → `I`/`i`, 4 → `IV`/`iv`).
///
/// Римская цифра в верхнем или нижнем регистре (1 → `I`/`i`, 4 → `IV`/`iv`).
fn roman(n: u64, lower: bool) -> String {
    const TABLE: [(u64, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    let mut n = n;
    for (v, s) in TABLE {
        while n >= v {
            n -= v;
            out.push_str(s);
        }
    }
    if lower {
        out.to_lowercase()
    } else {
        out
    }
}

/// Renders inlines as plain text (links — `[text](url)`, Br/Tab — space).
///
/// Рендерит инлайны как обычный текст (ссылки — `[text](url)`, Br/Tab —
/// пробел).
fn render_inlines_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for it in inlines {
        match it {
            Inline::Text(t) => match &t.url {
                Some(url) => out.push_str(&format!("[{}]({})", t.text, url)),
                None => out.push_str(&t.text),
            },
            Inline::Br | Inline::Tab => out.push(' '),
        }
    }
    out
}

/// Renders inlines as Markdown, applying styling markers to each text run.
///
/// Рендерит инлайны как Markdown, применяя маркеры оформления к каждому
/// текстовому прогону.
fn render_inlines_md(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for it in inlines {
        match it {
            Inline::Text(t) => {
                let body = escape_md(&t.text);
                let styled = if t.italic {
                    format!("*{body}*")
                } else {
                    body
                };
                let styled = if t.bold { format!("**{styled}**") } else { styled };
                let styled = if t.strike { format!("~~{styled}~~") } else { styled };
                match &t.url {
                    Some(url) => out.push_str(&format!("[{styled}]({url})")),
                    None => out.push_str(&styled),
                }
            }
            Inline::Br | Inline::Tab => out.push(' '),
        }
    }
    out
}

/// Escapes Markdown special characters inside inline text
/// (the backslash itself first).
///
/// Экранирует специальные символы Markdown внутри инлайн-текста
/// (обратный слеш — в первую очередь).
fn escape_md(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '[' | ']' | '#' | '>' | '!') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Escapes the pipe character for use inside a table cell.
///
/// Экранирует символ пайпа для использования внутри ячейки таблицы.
fn escape_md_cell(s: &str) -> String {
    s.replace('|', "\\|")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;



    fn make_docx(files: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, content) in files {
            writer
                .start_file(
                    name,
                    zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Stored),
                )
                .unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn doc(body: &str) -> String {
        format!(
            "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
             xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><w:body>{body}</w:body></w:document>"
        )
    }

    /// A ZIP with a valid central directory but a corrupted DEFLATE payload
    /// for `word/document.xml`: the entry is found by name, but
    /// decompression fails. (A truncated STORED entry would not work — the
    /// read returns 0 bytes instead of an error.)
    ///
    /// ZIP с валидным центральным каталогом, но повреждённым DEFLATE-плато
    /// для `word/document.xml`: запись находится по имени, но распаковка
    /// падает. (Усечённая STORED-запись не сработала бы — чтение возвращает
    /// 0 байт вместо ошибки.)
    fn corrupt_deflate_docx() -> Vec<u8> {
        const NAME: &[u8] = b"word/document.xml";
        // Not a full deflate stream (truncated "stored" block): the archive
        // stays readable, but the payload cannot be decompressed.
        // Не полный deflate-поток (усечённый "stored"-блок): архив остаётся
        // читаемым, а распаковка плато — нет.
        const DATA: [u8; 3] = [0x01, 0x02, 0x03];
        let u16 = |v: u16| v.to_le_bytes();
        let u32 = |v: u32| v.to_le_bytes();

        // Local file header + the "compressed" payload.
        // Локальный заголовок файла + «сжатое» плато.
        let mut z = Vec::new();
        z.extend_from_slice(&u32(0x04034B50));
        // version needed to read
        // версия, необходимая для чтения
        z.extend_from_slice(&u16(20));
        // flags
        // флаги
        z.extend_from_slice(&u16(0));
        // method: deflate
        // метод: deflate
        z.extend_from_slice(&u16(8));
        // modification time
        // время изменения
        z.extend_from_slice(&u16(0));
        // modification date
        // дата изменения
        z.extend_from_slice(&u16(0x05DE));
        // crc (checked after inflate)
        // crc (проверяется после inflate)
        z.extend_from_slice(&u32(0xDEAD_BEEF));
        z.extend_from_slice(&u32(DATA.len() as u32));
        // declared uncompressed size
        // заявленный размер без сжатия
        z.extend_from_slice(&u32(42));
        z.extend_from_slice(&u16(NAME.len() as u16));
        // extra field length
        // длина доп. поля
        z.extend_from_slice(&u16(0));
        z.extend_from_slice(NAME);
        z.extend_from_slice(&DATA);

        // Central directory record.
        // Запись центрального каталога.
        let cd_offset = z.len() as u32;
        let mut cd = Vec::new();
        cd.extend_from_slice(&u32(0x02014B50));
        // creation version
        // версия создания
        cd.extend_from_slice(&u16(20));
        // version needed to read
        // версия, необходимая для чтения
        cd.extend_from_slice(&u16(20));
        // flags
        // флаги
        cd.extend_from_slice(&u16(0));
        // method: deflate
        // метод: deflate
        cd.extend_from_slice(&u16(8));
        // modification time
        // время изменения
        cd.extend_from_slice(&u16(0));
        // modification date
        // дата изменения
        cd.extend_from_slice(&u16(0x05DE));
        cd.extend_from_slice(&u32(0xDEAD_BEEF));
        cd.extend_from_slice(&u32(DATA.len() as u32));
        cd.extend_from_slice(&u32(42));
        cd.extend_from_slice(&u16(NAME.len() as u16));
        // extra field length
        // длина доп. поля
        cd.extend_from_slice(&u16(0));
        // comment length
        // длина комментария
        cd.extend_from_slice(&u16(0));
        // disk number (start)
        // номер диска (начало)
        cd.extend_from_slice(&u16(0));
        // internal attributes
        // внутренние атрибуты
        cd.extend_from_slice(&u16(0));
        // external attributes
        // внешние атрибуты
        cd.extend_from_slice(&u32(0));
        // local header offset
        // смещение локального заголовка
        cd.extend_from_slice(&u32(0));
        cd.extend_from_slice(NAME);

        // End of central directory.
        // Конец центрального каталога.
        z.extend_from_slice(&cd);
        z.extend_from_slice(&u32(0x06054B50));
        // disk number
        // номер диска
        z.extend_from_slice(&u16(0));
        // disk with the central directory
        // диск с центральным каталогом
        z.extend_from_slice(&u16(0));
        // entries on this disk
        // записи на этом диске
        z.extend_from_slice(&u16(1));
        // total entries
        // всего записей
        z.extend_from_slice(&u16(1));
        z.extend_from_slice(&u32(cd.len() as u32));
        z.extend_from_slice(&u32(cd_offset));
        // comment length
        // длина комментария
        z.extend_from_slice(&u16(0));
        z
    }

    const RELS_EXTERNAL: &str = r##"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/page" TargetMode="External"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="#bookmark"/></Relationships>"##;

    // -- parse: input validation ------------------------------------------------
    // -- parse: проверка входных данных ----------------------------------------

    #[test]
    fn parse_rejects_non_zip_data() {
        let e = parse(b"Microsoft Word Document 97-2003").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(e.message.contains(".docx"), "message was: {}", e.message);
        assert!(e.message.contains(".doc"), "message was: {}", e.message);
    }

    #[test]
    fn parse_rejects_truncated_zip() {
        let e = parse(b"PK\x03\x04garbage-that-is-not-a-zip").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(e.message.contains("ZIP archive"), "message was: {}", e.message);
    }

    #[test]
    fn parse_rejects_zip_without_document_xml() {
        let bytes = make_docx(&[("word/styles.xml", "<styles/>"), ("[Content_Types].xml", "")]);
        let e = parse(&bytes).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(e.message.contains("word/document.xml"), "message was: {}", e.message);
    }

    #[test]
    fn parse_rejects_malformed_document_xml() {
        let cases = [
            (doc("<w:p><w:r><w:t>unclosed"), "mismatched closing tag"),
            (doc("<w:p></w:document>"), "mismatched closing tag"),
            (doc("<w:p><w:r><w:t>&bogus;</w:t></w:r></w:p>"), "malformed XML entity"),
        ];
        for (body, needle) in cases {
            let e = parse(&make_docx(&[("word/document.xml", &body)])).unwrap_err();
            assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
            assert!(
                e.message.contains(needle),
                "expected '{needle}' in message, was: {}",
                e.message
            );
        }
    }

    #[test]
    fn parse_xml_rejects_truncated_input() {
        let e = parse_xml(b"<a><b>").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(
            e.message.contains("unexpected end of document.xml"),
            "message was: {}",
            e.message
        );
    }

    #[test]
    fn parse_xml_reports_early_reader_errors() {
        // An unclosed CDATA / comment makes read_event_into fail; the parser
        // error must surface as a 400 with a clear message.
        // Незакрытые CDATA / комментарий приводят к падению read_event_into;
        // ошибка парсера должна появиться как 400 с понятным сообщением.
        let cases: [&[u8]; 2] = [b"<a><![CDATA[unterminated", b"<a><!-- unclosed"];
        for body in cases {
            let e = parse_xml(body).unwrap_err();
            assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
            assert!(
                e.message.contains("failed to parse document.xml"),
                "message was: {}",
                e.message
            );
        }
    }

    #[test]
    fn read_entry_surfaces_read_failures() {
        // A valid central directory but a corrupted DEFLATE payload: the
        // entry is found, decompression fails, and the error is JSON 500.
        // Валидный центральный каталог, но повреждённое DEFLATE-плато:
        // запись находится, распаковка падает, а ошибка — JSON 500.
        let bytes = corrupt_deflate_docx();
        let mut archive = ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
        let e = read_entry(&mut archive, "word/document.xml").unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            e.message.contains("word/document.xml"),
            "message was: {}",
            e.message
        );
    }

    #[test]
    fn parse_rejects_malformed_attributes() {
        // An attribute without a value is invalid OOXML; we return it as 400.
        // Атрибут без значения — невалидный OOXML; отдаём его как 400.
        let bytes =
            make_docx(&[("word/document.xml", &doc("<w:p a=\"b\" c><w:r><w:t>x</w:t></w:r></w:p>"))]);
        let e = parse(&bytes).unwrap_err();
        assert_eq!(e.status, axum::http::StatusCode::BAD_REQUEST);
        assert!(
            e.message.contains("failed to parse an attribute"),
            "message was: {}",
            e.message
        );
    }

    /// Expected IR of a single plain paragraph containing `text`.
    ///
    /// Ожидаемое IR одного обычного абзаца, содержащего `text`.
    fn single_para(text: &str) -> Docx {
        Docx {
            blocks: vec![Block::Para(Para {
                level: 0,
                list: None,
                inlines: vec![Inline::Text(Text::plain(text))],
            })],
            numbering: BTreeMap::new(),
        }
    }

    #[test]
    fn parse_keeps_raw_value_for_unknown_entities_in_attributes() {
        // Unknown entities in attribute values are not fatal: the raw value
        // is kept and parsing continues (the values are metadata only).
        // Неизвестные сущности в значениях атрибутов не фатальны: исходное
        // значение сохраняется, и разбор продолжается (значения здесь —
        // только метаданные).
        let bytes =
            make_docx(&[("word/document.xml", &doc("<w:p w:val=\"&unknown;\"><w:r><w:t>x</w:t></w:r></w:p>"))]);
        assert_eq!(parse(&bytes).unwrap(), single_para("x"));
    }

    #[test]
    fn parse_ignores_comments_and_processing_instructions() {
        let bytes = make_docx(&[(
            "word/document.xml",
            &doc("<w:p><!-- note --><?pi data?><w:r><w:t>x</w:t></w:r></w:p>"),
        )]);
        assert_eq!(parse(&bytes).unwrap(), single_para("x"));
    }

    #[test]
    fn parse_keeps_bare_text_nodes_outside_runs() {
        // A w:t directly under w:p (rare, but legal) is rendered as plain
        // text; both parts are plain, so coalesce merges them into one run.
        // w:t прямо под w:p (редко, но допустимо) рендерится как обычный
        // текст; обе части plain, поэтому coalesce склеивает их в один прогон.
        let bytes = make_docx(&[(
            "word/document.xml",
            &doc("<w:p><w:t>bare</w:t><w:r><w:t>run</w:t></w:r></w:p>"),
        )]);
        assert_eq!(parse(&bytes).unwrap(), single_para("barerun"));
    }

    #[test]
    fn parse_drops_tables_without_rows() {
        // A table without w:tr rows is dropped entirely.
        // Таблица без строк w:tr отбрасывается целиком.
        let bytes = make_docx(&[("word/document.xml", &doc("<w:tbl><w:tblGrid><w:gridCol/></w:tblGrid></w:tbl>"))]);
        let d = parse(&bytes).unwrap();
        assert!(d.blocks.is_empty());
    }

    #[test]
    fn parse_skips_text_and_unknown_nodes_around_table_rows() {
        let body = "<w:tbl> junk <w:tblGrid><w:gridCol/></w:tblGrid>\
                    <w:tr> junk <w:tc> junk <w:p><w:r><w:t>ok</w:t></w:r></w:p></w:tc> junk </w:tr></w:tbl>";
        let bytes = make_docx(&[("word/document.xml", &doc(body))]);
        let d = parse(&bytes).unwrap();
        assert_eq!(
            d,
            Docx {
                blocks: vec![Block::Table(Table {
                    rows: vec![vec![Cell {
                        inlines: vec![Inline::Text(Text::plain("ok"))],
                    }]],
                })],
                numbering: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn parse_drops_empty_nested_tables_inside_cells() {
        // A nested w:tbl inside a cell, which build_table drops (no rows),
        // adds nothing; the cell's own text is kept.
        // Вложенная w:tbl внутри ячейки, которую build_table отбрасывает
        // (нет строк), ничего не добавляет; собственный текст ячейки
        // сохраняется.
        let body = "<w:tbl><w:tblGrid><w:gridCol/></w:tblGrid>\
                    <w:tr><w:tc>\
                    <w:tbl><w:tblGrid/></w:tbl>\
                    <w:p><w:r><w:t>kept</w:t></w:r></w:p>\
                    </w:tc></w:tr></w:tbl>";
        let bytes = make_docx(&[("word/document.xml", &doc(body))]);
        assert_eq!(
            parse(&bytes).unwrap(),
            Docx {
                blocks: vec![Block::Table(Table {
                    rows: vec![vec![Cell {
                        inlines: vec![Inline::Text(Text::plain("kept"))],
                    }]],
                })],
                numbering: BTreeMap::new(),
            }
        );
    }

    // -- parse: full document ---------------------------------------------------
    // -- parse: полный документ --------------------------------------------------

    const FULL_BODY: &str = concat!(
        "<w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr>",
        "<w:r><w:t>Hello &amp; world</w:t></w:r></w:p>",
        "<w:p><w:pPr><w:pStyle w:val=\"Заголовок2\"/></w:pPr>",
        "<w:r><w:t>Русский</w:t></w:r></w:p>",
        "<w:p><w:pPr><w:pStyle w:val=\"Heading9\"/></w:pPr>",
        "<w:r><w:t>Deep</w:t></w:r></w:p>",
        "<w:p><w:r><w:t> </w:t></w:r></w:p>",
        "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"1\"/></w:numPr></w:pPr>",
        "<w:r><w:t>item</w:t></w:r></w:p>",
        "<w:p>",
        "<w:r><w:rPr><w:b/><w:i/><w:strike/></w:rPr><w:t>bold</w:t></w:r>",
        "<w:r><w:t xml:space=\"preserve\"> and </w:t></w:r>",
        "<w:r><w:rPr><w:i/><w:strike w:val=\"0\"/></w:rPr><w:t>half</w:t></w:r>",
        "<w:r><w:br/><w:t>after</w:t></w:r>",
        "</w:p>",
        "<w:p><w:hyperlink r:id=\"rId1\"><w:r><w:t>link</w:t></w:r></w:hyperlink>",
        "<w:r><w:rPr><w:strike w:val=\"false\"/></w:rPr><w:t>off</w:t></w:r></w:p>",
        "<w:tbl><w:tr>",
        "<w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc>",
        "<w:tc><w:tbl><w:tr><w:tc><w:p><w:r><w:t>N</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:tc>",
        "</w:tr><w:tr>",
        "<w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>",
        "<w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>",
        "</w:tr></w:tbl>",
    );

    #[test]
    fn parse_builds_full_ir() {
        let bytes = make_docx(&[
            ("word/document.xml", &doc(FULL_BODY)),
            ("word/_rels/document.xml.rels", RELS_EXTERNAL),
        ]);
        let d = parse(&bytes).unwrap();
        assert_eq!(
            d,
            Docx {
                blocks: vec![
                    Block::Para(Para {
                        level: 1,
                        list: None,
                        inlines: vec![Inline::Text(Text {
                            text: "Hello & world".into(),
                            bold: false,
                            italic: false,
                            strike: false,
                            url: None,
                        })],
                    }),
                    Block::Para(Para {
                        level: 2,
                        list: None,
                        inlines: vec![Inline::Text(Text::plain("Русский"))],
                    }),
                    Block::Para(Para {
                        level: 6,
                        list: None,
                        inlines: vec![Inline::Text(Text::plain("Deep"))],
                    }),
                    Block::Para(Para {
                        level: 0,
                        list: Some((1, 0)),
                        inlines: vec![Inline::Text(Text::plain("item"))],
                    }),
                    Block::Para(Para {
                        level: 0,
                        list: None,
                        inlines: vec![
                            Inline::Text(Text {
                                text: "bold".into(),
                                bold: true,
                                italic: true,
                                strike: true,
                                url: None,
                            }),
                            Inline::Text(Text::plain(" and ")),
                            Inline::Text(Text {
                                text: "half".into(),
                                bold: false,
                                italic: true,
                                strike: false,
                                url: None,
                            }),
                            Inline::Br,
                            Inline::Text(Text::plain("after")),
                        ],
                    }),
                    Block::Para(Para {
                        level: 0,
                        list: None,
                        inlines: vec![
                            Inline::Text(Text {
                                text: "link".into(),
                                bold: false,
                                italic: false,
                                strike: false,
                                url: Some("https://example.com/page".into()),
                            }),
                            Inline::Text(Text::plain("off")),
                        ],
                    }),
                    Block::Table(Table {
                        rows: vec![
                            vec![
                                Cell {
                                    inlines: vec![
                                        Inline::Text(Text::plain("A1")),
                                        Inline::Text(Text::plain(" ")),
                                        Inline::Text(Text::plain("A2")),
                                    ],
                                },
                                Cell {
                                    inlines: vec![Inline::Text(Text::plain("N"))],
                                },
                            ],
                            vec![
                                Cell {
                                    inlines: vec![Inline::Text(Text::plain("B"))],
                                },
                                Cell {
                                    inlines: vec![Inline::Text(Text::plain("C"))],
                                },
                            ],
                        ],
                    }),
                ],
                numbering: BTreeMap::new(),
            }
        );
    }

    #[test]
    fn parse_drops_unresolvable_and_internal_links() {
        let body = "<w:p><w:hyperlink r:id=\"rIdMissing\"><w:r><w:t>a</w:t></w:r></w:hyperlink>\
                    <w:hyperlink r:id=\"rId2\"><w:r><w:t>b</w:t></w:r></w:hyperlink></w:p>";
        let bytes = make_docx(&[
            ("word/document.xml", &doc(body)),
            ("word/_rels/document.xml.rels", RELS_EXTERNAL),
        ]);
        // Both links are rendered as plain text and merged into one run.
        // Обе ссылки рендерятся как обычный текст и склеиваются в один прогон.
        assert_eq!(parse(&bytes).unwrap(), single_para("ab"));
    }

    #[test]
    fn parse_survives_missing_and_corrupt_rels() {
        let body = "<w:p><w:hyperlink r:id=\"rId1\"><w:r><w:t>link</w:t></w:r></w:hyperlink></w:p>";
        let d1 = parse(&make_docx(&[("word/document.xml", &doc(body))])).unwrap();
        let d2 = parse(&make_docx(&[
            ("word/document.xml", &doc(body)),
            ("word/_rels/document.xml.rels", "garbage"),
        ]))
        .unwrap();
        for d in [&d1, &d2] {
            assert_eq!(
                *d,
                single_para("link"),
                "a link must be rendered as plain text"
            );
        }
    }

    #[test]
    fn parse_uses_body_directly_when_missing() {
        let xml = "<w:document xmlns:w=\"w\"><w:p><w:r><w:t>x</w:t></w:r></w:p></w:document>";
        let d = parse(&make_docx(&[("word/document.xml", xml)])).unwrap();
        assert_eq!(d.blocks.len(), 1);
    }

    #[test]
    fn parse_cdata_and_empty_table_handling() {
        let body = "<w:p><w:r><w:t><![CDATA[a & b]]></w:t></w:r></w:p>\
                    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>keep</w:t></w:r></w:p></w:tc></w:tr></w:tbl>\
                    <w:tbl><w:tr><w:tc><w:p><w:r><w:t> </w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
        let expected = Docx {
            blocks: vec![
                Block::Para(Para {
                    level: 0,
                    list: None,
                    inlines: vec![Inline::Text(Text::plain("a & b"))],
                }),
                Block::Table(Table {
                    rows: vec![vec![Cell {
                        inlines: vec![Inline::Text(Text::plain("keep"))],
                    }]],
                }),
            ],
            numbering: BTreeMap::new(),
        };
        let d = parse(&make_docx(&[("word/document.xml", &doc(body))])).unwrap();
        assert_eq!(d, expected, "an empty table must be dropped");
    }

    // -- to_text --------------------------------------------------------------

    #[test]
    fn to_text_renders_full_document() {
        let d = parse(&make_docx(&[
            ("word/document.xml", &doc(FULL_BODY)),
            ("word/_rels/document.xml.rels", RELS_EXTERNAL),
        ]))
        .unwrap();
        assert_eq!(
            to_text(&d),
            "Hello & world\n\
             Русский\n\
             Deep\n\
             • item\n\
             bold and half after\n\
             [link](https://example.com/page)off\n\
             A1 A2\tN\n\
             B\tC"
        );
    }

    #[test]
    fn to_text_of_empty_document_is_empty() {
        assert_eq!(to_text(&parse(&make_docx(&[("word/document.xml", &doc(""))])).unwrap()), "");
    }

    // -- to_markdown ----------------------------------------------------------

    #[test]
    fn to_markdown_renders_full_document() {
        let d = parse(&make_docx(&[
            ("word/document.xml", &doc(FULL_BODY)),
            ("word/_rels/document.xml.rels", RELS_EXTERNAL),
        ]))
        .unwrap();
        assert_eq!(
            to_markdown(&d),
            "# Hello & world\n\
             \n\
             ## Русский\n\
             \n\
             ###### Deep\n\
             \n\
             - item\n\
             \n\
             ~~***bold***~~ and *half* after\n\
             \n\
             [link](https://example.com/page)off\n\
             \n\
             | A1 A2 | N |\n\
             | --- | --- |\n\
             | B | C |\n"
        );
    }

    #[test]
    fn to_markdown_escapes_special_characters() {
        let body = "<w:p><w:r><w:t>a*b_c~`d[e]f#g>h!i</w:t></w:r></w:p>\
                    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>x|y</w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
        let d = parse(&make_docx(&[("word/document.xml", &doc(body))])).unwrap();
        assert_eq!(
            to_markdown(&d),
            "a\\*b\\_c\\~`d\\[e\\]f\\#g\\>h\\!i\n\
             \n\
             | x\\|y |\n\
             | --- |\n"
        );
    }

    #[test]
    fn to_markdown_of_empty_document_is_newline() {
        let d = parse(&make_docx(&[("word/document.xml", &doc(""))])).unwrap();
        assert_eq!(to_markdown(&d), "\n");
    }

    // -- helpers ------------------------------------------------------------------
    // -- хелперы -------------------------------------------------------------------

    #[test]
    fn heading_level_maps_styles() {
        assert_eq!(heading_level("Heading1"), Some(1));
        assert_eq!(heading_level("Heading6"), Some(6));
        assert_eq!(heading_level("Heading7"), Some(6));
        assert_eq!(heading_level("Heading9"), Some(6));
        assert_eq!(heading_level("Title"), Some(1));
        assert_eq!(heading_level("Заголовок3"), Some(3));
        assert_eq!(heading_level("Заголовок9"), Some(6));
        assert_eq!(heading_level("ListParagraph"), None);
        assert_eq!(heading_level("Heading"), None);
        assert_eq!(heading_level("Heading0"), None);
        assert_eq!(heading_level("heading1"), None);
        assert_eq!(heading_level(" Heading1 "), Some(1));
    }

    #[test]
    fn style_flag_respects_val() {
        let rpr = |s: &str| -> Elem {
            let d = format!("<w:rPr>{s}</w:rPr>");
            parse_xml(d.as_bytes()).unwrap()
        };
        assert!(style_flag(Some(&rpr("<w:b/>")), "b"));
        assert!(style_flag(Some(&rpr("<w:b w:val=\"1\"/>")), "b"));
        assert!(style_flag(Some(&rpr("<w:b w:val=\"true\"/>")), "b"));
        assert!(!style_flag(Some(&rpr("<w:b w:val=\"0\"/>")), "b"));
        assert!(!style_flag(Some(&rpr("<w:b w:val=\"false\"/>")), "b"));
        assert!(!style_flag(Some(&rpr("<w:b w:val=\"none\"/>")), "b"));
        assert!(!style_flag(Some(&rpr("<w:i/>")), "b"));
        assert!(!style_flag(None, "b"));
    }

    #[test]
    fn coalesce_merges_only_identical_runs() {
        let mut v = vec![
            Inline::Text(Text {
                text: "a".into(),
                bold: true,
                italic: false,
                strike: false,
                url: None,
            }),
            Inline::Text(Text {
                text: "b".into(),
                bold: true,
                italic: false,
                strike: false,
                url: None,
            }),
            Inline::Br,
            Inline::Text(Text {
                text: "c".into(),
                bold: false,
                italic: false,
                strike: false,
                url: None,
            }),
        ];
        coalesce(&mut v);
        assert_eq!(v.len(), 3);
        assert_eq!(
            v[0],
            Inline::Text(Text {
                text: "ab".into(),
                bold: true,
                italic: false,
                strike: false,
                url: None,
            })
        );
    }

    #[test]
    fn parse_rels_keeps_only_external_targets() {
        let rels = parse_rels(
            b"<Relationships><Relationship Id=\"a\" Target=\"https://x\" TargetMode=\"External\"/>\
              <Relationship Id=\"b\" Target=\"https://y\"/>\
              <Relationship Id=\"c\" Target=\"\" TargetMode=\"External\"/>\
              <Relationship Target=\"https://z\" TargetMode=\"External\"/></Relationships>",
        );
        assert_eq!(rels.len(), 1);
        assert_eq!(rels.get("a").map(String::as_str), Some("https://x"));
    }

    #[test]
    fn parse_rels_of_garbage_is_empty() {
        assert!(parse_rels(b"not xml at all").is_empty());
    }

    /// One numbered-list level with a `numFmt` and a `lvlText` template.
    ///
    /// Один уровень нумерованного списка: `numFmt` и шаблон `lvlText`.
    fn lf(num_fmt: &str, lvl_text: &str) -> LevelFmt {
        LevelFmt {
            num_fmt: num_fmt.into(),
            lvl_text: lvl_text.into(),
        }
    }

    /// A `Docx` with one list definition (`numId=5`) and no blocks.
    ///
    /// `Docx` с одним определением списка (`numId=5`) без блоков.
    fn numbered_doc(levels: Vec<LevelFmt>) -> Docx {
        Docx {
            blocks: Vec::new(),
            numbering: BTreeMap::from([(5, levels)]),
        }
    }

    #[test]
    fn parse_numbering_maps_num_to_sorted_levels() {
        let xml = concat!(
            "<w:numbering>",
            // No abstractNumId — skipped.
            // Без abstractNumId — пропускается.
            "<w:abstractNum><w:lvl w:ilvl=\"0\"><w:lvlText w:val=\"%1.\"/></w:lvl></w:abstractNum>",
            // Levels out of order — must come out sorted by ilvl.
            // Уровни в беспорядке — результат должен отсортироваться по ilvl.
            "<w:abstractNum w:abstractNumId=\"2\">",
            "<w:lvl w:ilvl=\"1\"><w:numFmt w:val=\"lowerLetter\"/><w:lvlText w:val=\"%2.\"/></w:lvl>",
            "<w:lvl><w:numFmt w:val=\"decimal\"/><w:lvlText w:val=\"%1.\"/></w:lvl>",
            "</w:abstractNum>",
            // Bullet without lvlText.
            // Маркер без lvlText.
            "<w:abstractNum w:abstractNumId=\"7\"><w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"bullet\"/></w:lvl></w:abstractNum>",
            // No numId / bad numId — both skipped.
            // Без numId / некорректный numId — оба пропускаются.
            "<w:num><w:abstractNumId w:val=\"2\"/></w:num>",
            "<w:num w:numId=\"x\"><w:abstractNumId w:val=\"2\"/></w:num>",
            "<w:num w:numId=\"3\"><w:abstractNumId w:val=\"2\"/></w:num>",
            "<w:num w:numId=\"4\"><w:abstractNumId w:val=\"7\"/></w:num>",
            // Unknown abstractNumId / missing abstractNumId — skipped.
            // Неизвестный abstractNumId / его отсутствие — пропускаются.
            "<w:num w:numId=\"5\"><w:abstractNumId w:val=\"99\"/></w:num>",
            "<w:num w:numId=\"6\"/>",
            "</w:numbering>"
        );
        let m = parse_numbering(xml.as_bytes());
        assert_eq!(m.len(), 2);
        let l = &m[&3];
        assert_eq!(l, &vec![lf("decimal", "%1."), lf("lowerLetter", "%2.")]);
        assert_eq!(m[&4], vec![lf("bullet", "")]);
    }

    #[test]
    fn parse_numbering_skips_text_and_foreign_nodes() {
        // Whitespace text at the top level and inside an abstractNum, plus a
        // non-`lvl` child element, must all be skipped without error.
        // Пробельный текст на верхнем уровне и внутри abstractNum, а также
        // дочерний элемент, не являющийся `lvl`, — пропускаются без ошибки.
        let xml = concat!(
            "<w:numbering> ",
            "<w:abstractNum w:abstractNumId=\"1\"> junk ",
            "<w:other/>",
            "<w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/><w:lvlText w:val=\"%1.\"/></w:lvl>",
            "</w:abstractNum> ",
            "<w:num w:numId=\"3\"><w:abstractNumId w:val=\"1\"/></w:num>",
            "</w:numbering>"
        );
        let m = parse_numbering(xml.as_bytes());
        assert_eq!(m.len(), 1);
        assert_eq!(m[&3], vec![lf("decimal", "%1.")]);
    }

    #[test]
    fn parse_numbering_of_unparseable_xml_is_empty() {
        // A truncated document fails to parse — the lenient path returns
        // no definitions instead of an error.
        // Усечённый документ не разбирается — мягкий путь возвращает пустую
        // карту, а не ошибку.
        assert!(parse_numbering(b"<w:numbering><w:abstractNum").is_empty());
    }

    #[test]
    fn parse_style_numbering_resolves_based_on_chain() {
        let xml = concat!(
            "<w:styles>",
            "<w:style w:styleId=\"L1\"><w:pPr><w:numPr><w:ilvl w:val=\"1\"/><w:numId w:val=\"5\"/></w:numPr></w:pPr></w:style>",
            // Inherits L1's numbering through the basedOn chain.
            // Наследует нумерацию L1 по цепочке basedOn.
            "<w:style w:styleId=\"L2\"><w:basedOn w:val=\"L1\"/></w:style>",
            // No numbering anywhere in the chain — absent.
            // Нумерации нет по всей цепочке — стиля нет в карте.
            "<w:style w:styleId=\"plain\"/>",
            // Empty styleId — skipped.
            // Пустой styleId — пропускается.
            "<w:style/>",
            "</w:styles>"
        );
        let m = parse_style_numbering(xml.as_bytes());
        assert_eq!(m, BTreeMap::from([("L1".to_string(), (5, 1)), ("L2".to_string(), (5, 1))]));
    }

    #[test]
    fn parse_style_numbering_survives_cycle_and_ghost_base() {
        // A basedOn cycle must not loop forever.
        // Цикл basedOn не должен приводить к зацикливанию.
        let cycle =
            b"<w:styles><w:style w:styleId=\"a\"><w:basedOn w:val=\"b\"/></w:style><w:style w:styleId=\"b\"><w:basedOn w:val=\"a\"/></w:style></w:styles>";
        assert!(parse_style_numbering(cycle).is_empty());
        // A base style that does not exist stops the chain.
        // Неподведённый базовый стиль обрывает цепочку.
        let ghost = b"<w:styles><w:style w:styleId=\"a\"><w:basedOn w:val=\"ghost\"/></w:style></w:styles>";
        assert!(parse_style_numbering(ghost).is_empty());
    }

    #[test]
    fn parse_style_numbering_skips_text_and_foreign_nodes() {
        // Top-level whitespace text and a non-`style` child element are both
        // skipped without error; real styles still resolve.
        // Пробельный текст верхнего уровня и дочерний элемент, не являющийся
        // `style`, — пропускаются без ошибки; настоящие стили разрешаются.
        let xml = concat!(
            "<w:styles> ",
            "<w:docDefaults/>",
            "<w:style w:styleId=\"L1\"><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"5\"/></w:numPr></w:pPr></w:style>",
            "</w:styles>"
        );
        let m = parse_style_numbering(xml.as_bytes());
        assert_eq!(m, BTreeMap::from([("L1".to_string(), (5, 0))]));
    }

    #[test]
    fn parse_style_numbering_of_unparseable_xml_is_empty() {
        assert!(parse_style_numbering(b"<w:styles><w:style").is_empty());
    }

    fn para_xml(body: &str) -> Elem {
        parse_xml(
            format!(
                "<w:p xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">{body}</w:p>"
            )
            .as_bytes(),
        )
        .unwrap()
    }

    #[test]
    fn build_para_resolves_list_membership() {
        let style_num = BTreeMap::from([
            ("L1".to_string(), (7, 0)),
            ("L2".to_string(), (7, 1)),
        ]);
        let rels = BTreeMap::new();

        // Numbering comes from the paragraph style.
        // Нумерация задаётся стилем абзаца.
        let p = para_xml("<w:pPr><w:pStyle w:val=\"L1\"/></w:pPr><w:r><w:t>x</w:t></w:r>");
        assert_eq!(build_para(&p, &rels, &style_num).list, Some((7, 0)));

        // A direct numPr overrides the style's numbering.
        // Прямой numPr переопределяет нумерацию стиля.
        let p = para_xml("<w:pPr><w:pStyle w:val=\"L1\"/><w:numPr><w:ilvl w:val=\"2\"/><w:numId w:val=\"9\"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r>");
        assert_eq!(build_para(&p, &rels, &style_num).list, Some((9, 2)));

        // numId=0 turns numbering off even for a numbered style.
        // numId=0 отключает нумерацию, даже у нумерованного стиля.
        let p = para_xml("<w:pPr><w:pStyle w:val=\"L2\"/><w:numPr><w:ilvl w:val=\"1\"/><w:numId w:val=\"0\"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r>");
        assert!(build_para(&p, &rels, &style_num).list.is_none());

        // A numPr without numId keeps the style's value.
        // numPr без numId сохраняет значение стиля.
        let p = para_xml("<w:pPr><w:pStyle w:val=\"L2\"/><w:numPr><w:ilvl w:val=\"3\"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r>");
        assert_eq!(build_para(&p, &rels, &style_num).list, Some((7, 1)));

        // A numPr without ilvl defaults to level 0.
        // numPr без ilvl даёт уровень 0.
        let p = para_xml("<w:pPr><w:numPr><w:numId w:val=\"4\"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r>");
        assert_eq!(build_para(&p, &rels, &style_num).list, Some((4, 0)));

        // An unparseable ilvl value also defaults to level 0.
        // Не распарсенный ilvl тоже даёт уровень 0.
        let p = para_xml("<w:pPr><w:numPr><w:ilvl w:val=\"?\"/><w:numId w:val=\"4\"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r>");
        assert_eq!(build_para(&p, &rels, &style_num).list, Some((4, 0)));

        // No properties at all.
        // Абзац без свойств.
        let p = para_xml("<w:r><w:t>x</w:t></w:r>");
        assert!(build_para(&p, &rels, &style_num).list.is_none());
    }

    #[test]
    fn list_marker_builds_two_level_labels() {
        let doc = numbered_doc(vec![lf("decimal", "%1."), lf("decimal", "%1.%2.")]);
        let mut c = BTreeMap::new();
        assert_eq!(list_marker(&doc, 5, 0, &mut c).as_deref(), Some("1."));
        assert_eq!(list_marker(&doc, 5, 1, &mut c).as_deref(), Some("1.1."));
        assert_eq!(list_marker(&doc, 5, 1, &mut c).as_deref(), Some("1.2."));
        // A shallower item advances its counter and resets the deeper one.
        // Пункт верхнего уровня продвигает свой счётчик и сбрасывает глубокий.
        assert_eq!(list_marker(&doc, 5, 0, &mut c).as_deref(), Some("2."));
        assert_eq!(list_marker(&doc, 5, 1, &mut c).as_deref(), Some("2.1."));
    }

    #[test]
    fn list_marker_falls_back_for_bullets_and_unknown_lists() {
        let doc = numbered_doc(vec![lf("bullet", "•")]);
        let mut c = BTreeMap::new();
        assert!(list_marker(&doc, 5, 0, &mut c).is_none());
        // The counter must not even be touched for bullets.
        // Счётчик маркера вообще не должен трогаться.
        assert!(c.get(&5).is_none());
        // A numId without a definition falls back too.
        // numId без определения тоже отпадает.
        assert!(list_marker(&doc, 9, 0, &mut c).is_none());

        // A level beyond the defined ones clamps to the last level.
        // Уровень выше определённых приводится к последнему.
        let doc = numbered_doc(vec![lf("decimal", "%1.")]);
        let mut c = BTreeMap::new();
        assert_eq!(list_marker(&doc, 5, 7, &mut c).as_deref(), Some("1."));

        // A numbered level with an empty template falls back too.
        // Нумерованный уровень с пустым шаблоном тоже отпадает.
        let doc = numbered_doc(vec![lf("decimal", "")]);
        let mut c = BTreeMap::new();
        assert!(list_marker(&doc, 5, 0, &mut c).is_none());
    }

    #[test]
    fn list_marker_keeps_stray_percent_literal() {
        let doc = numbered_doc(vec![lf("decimal", "%1. %")]);
        let mut c = BTreeMap::new();
        assert_eq!(list_marker(&doc, 5, 0, &mut c).as_deref(), Some("1. %"));
    }

    #[test]
    fn list_marker_falls_back_for_empty_levels() {
        // A list definition that carries no levels at all falls back to the
        // renderer's own marker; the counter is left untouched.
        // Определение списка вообще без уровней откатывается к маркеру
        // рендерера; счётчик не трогается.
        let doc = numbered_doc(Vec::new());
        let mut c = BTreeMap::new();
        assert!(list_marker(&doc, 5, 0, &mut c).is_none());
        assert!(c.get(&5).is_none());
    }

    #[test]
    fn fmt_value_formats_letters_and_romans() {
        // Decimal and unknown formats.
        // Десятичный и неизвестные форматы.
        assert_eq!(fmt_value("decimal", 27), "27");
        assert_eq!(fmt_value("somethingElse", 3), "3");
        // Excel-like letters.
        // Буквы «как в Excel».
        assert_eq!(fmt_value("lowerLetter", 0), "a");
        assert_eq!(fmt_value("lowerLetter", 1), "a");
        assert_eq!(fmt_value("lowerLetter", 26), "z");
        assert_eq!(fmt_value("lowerLetter", 27), "aa");
        assert_eq!(fmt_value("upperLetter", 2), "B");
        // Roman numerals, both cases.
        // Римские цифры, оба регистра.
        assert_eq!(fmt_value("lowerRoman", 0), "");
        assert_eq!(fmt_value("lowerRoman", 1), "i");
        assert_eq!(fmt_value("lowerRoman", 4), "iv");
        assert_eq!(fmt_value("lowerRoman", 9), "ix");
        assert_eq!(fmt_value("lowerRoman", 40), "xl");
        assert_eq!(fmt_value("lowerRoman", 90), "xc");
        assert_eq!(fmt_value("lowerRoman", 199), "cxcix");
        assert_eq!(fmt_value("upperRoman", 19), "XIX");
        assert_eq!(fmt_value("upperRoman", 44), "XLIV");
    }

    #[test]
    fn parse_renders_two_level_numbered_lists() {
        // End-to-end: styles carry the numbering, the numbering comes from
        // word/numbering.xml, and the renderers number the items 1., 1.1., 2.
        // with separate counters per numId.
        // Сквозной тест: нумерацию задают стили, определения — в
        // word/numbering.xml, рендерер нумерует пункты 1., 1.1., 2. с
        // отдельными счётчиками для каждого numId.
        let numbering = concat!(
            "<w:numbering>",
            "<w:abstractNum w:abstractNumId=\"1\">",
            "<w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/><w:lvlText w:val=\"%1.\"/></w:lvl>",
            "<w:lvl w:ilvl=\"1\"><w:numFmt w:val=\"decimal\"/><w:lvlText w:val=\"%1.%2.\"/></w:lvl>",
            "</w:abstractNum>",
            "<w:abstractNum w:abstractNumId=\"2\">",
            "<w:lvl w:ilvl=\"0\"><w:numFmt w:val=\"decimal\"/><w:lvlText w:val=\"%1.\"/></w:lvl>",
            "</w:abstractNum>",
            "<w:num w:numId=\"5\"><w:abstractNumId w:val=\"1\"/></w:num>",
            "<w:num w:numId=\"6\"><w:abstractNumId w:val=\"2\"/></w:num>",
            "</w:numbering>"
        );
        let styles = concat!(
            "<w:styles>",
            "<w:style w:styleId=\"L1\"><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"5\"/></w:numPr></w:pPr></w:style>",
            "<w:style w:styleId=\"L2\"><w:pPr><w:numPr><w:ilvl w:val=\"1\"/><w:numId w:val=\"5\"/></w:numPr></w:pPr></w:style>",
            "<w:style w:styleId=\"L1B\"><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"6\"/></w:numPr></w:pPr></w:style>",
            "</w:styles>"
        );
        let body = "<w:p><w:pPr><w:pStyle w:val=\"L1\"/></w:pPr><w:r><w:t>first</w:t></w:r></w:p>"
            .to_string()
            + "<w:p><w:pPr><w:pStyle w:val=\"L2\"/></w:pPr><w:r><w:t>sub</w:t></w:r></w:p>"
            + "<w:p><w:pPr><w:pStyle w:val=\"L1\"/></w:pPr><w:r><w:t>second</w:t></w:r></w:p>"
            + "<w:p><w:pPr><w:pStyle w:val=\"L1B\"/></w:pPr><w:r><w:t>a</w:t></w:r></w:p>"
            + "<w:p><w:pPr><w:pStyle w:val=\"L1B\"/></w:pPr><w:r><w:t>b</w:t></w:r></w:p>";
        let bytes = make_docx(&[
            ("word/document.xml", &doc(&body)),
            ("word/numbering.xml", numbering),
            ("word/styles.xml", styles),
        ]);
        let d = parse(&bytes).unwrap();
        assert_eq!(d.blocks.len(), 5);
        assert_eq!(
            to_text(&d),
            "1. first\n1.1. sub\n2. second\n1. a\n2. b"
        );
        assert_eq!(
            to_markdown(&d),
            "1. first\n\n1.1. sub\n\n2. second\n\n1. a\n\n2. b\n"
        );
    }
}
