"""Generate test fixtures: a Russian invoice as PNG (scanned-style) and PDF."""
import os
from PIL import Image, ImageDraw, ImageFilter
from fpdf import FPDF

OUT_DIR = os.path.join(os.path.dirname(__file__), "fixtures")
os.makedirs(OUT_DIR, exist_ok=True)

LINES = [
    ("ИНН 7708502728", 28),
    ("КПП 770801001", 20),
    ("", 14),
    ("ООО «Ромашка»", 30),
    ("г. Москва, ул. Лесная, д. 12", 20),
    ("", 14),
    ("СЧЁТ-ФАКТУРА", 40),
    ("№ 123/04 от 15.04.2025", 28),
    ("", 14),
    ("Товар: канцелярские товары", 24),
    ("Кол-во: 120 шт", 24),
    ("Цена: 1 045,00 руб.", 24),
    ("", 14),
    ("ИТОГО: 125 400,50 руб.", 32),
    ("НДС 20%", 24),
    ("", 14),
    ("Директор Иванова А.П.            М.П.", 22),
]

W, MARGIN = 1200, 90
H = MARGIN * 2 + sum(sz for _, sz in LINES) + 40


def make_png():
    img = Image.new("RGB", (W, H), (255, 255, 255))
    draw = ImageDraw.Draw(img)
    try:
        from PIL import ImageFont

        def font(size):
            return ImageFont.truetype("C:/Windows/Fonts/arial.ttf", size)

        bold_font = lambda size: ImageFont.truetype("C:/Windows/Fonts/arialbd.ttf", size)
    except Exception:
        font = lambda size: ImageFont.load_default()
        bold_font = font

    y = MARGIN
    for text, size in LINES:
        if not text:
            y += size
            continue
        f = bold_font(size) if "СЧЁТ" in text or "ИТОГО" in text else font(size)
        draw.text((MARGIN, y), text, font=f, fill=(20, 20, 20))
        y += size + 6

    # slight blur to simulate a scan
    img = img.filter(ImageFilter.GaussianBlur(radius=1.2))
    path = os.path.join(OUT_DIR, "sample_invoice.png")
    img.save(path)
    print("wrote", path)


def make_pdf():
    pdf = FPDF()
    pdf.add_page()
    pdf.add_font("Arial", "", "C:/Windows/Fonts/arial.ttf")
    pdf.add_font("Arial", "B", "C:/Windows/Fonts/arialbd.ttf")
    for text, size in LINES:
        if not text:
            pdf.ln(6)
            continue
        bold = "СЧЁТ" in text or "ИТОГО" in text
        pdf.set_font("Arial", "B" if bold else "", size)
        pdf.cell(0, size * 0.5, text, new_x="LMARGIN", new_y="NEXT")
    path = os.path.join(OUT_DIR, "sample_invoice.pdf")
    pdf.output(path)
    print("wrote", path)


DOC_CONTENT_TYPES = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>
"""

DOC_ROOT_RELS = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>
"""

DOC_RELS = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/otchet" TargetMode="External"/>
</Relationships>
"""

DOC_DOCUMENT = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<w:body>
<w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Годовой отчёт</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Сводка</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Заголовок2"/></w:pPr><w:r><w:t>Детали</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Обычный текст, </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>жирный</w:t></w:r><w:r><w:t xml:space="preserve">, </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>курсив</w:t></w:r><w:r><w:t xml:space="preserve">, </w:t></w:r><w:r><w:rPr><w:strike/></w:rPr><w:t>зачёркнутый</w:t></w:r><w:r><w:t>.</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Первый пункт</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Второй пункт</w:t></w:r></w:p>
<w:p><w:hyperlink r:id="rId1"><w:r><w:t>внешняя ссылка</w:t></w:r></w:hyperlink></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>А1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Б1</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>А2</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Б2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body>
</w:document>
"""


def _write_zip(path, entries):
    import zipfile

    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in entries.items():
            z.writestr(name, data)


def make_docx_fixtures():
    # A minimal but complete .docx: heading styles (English and Russian),
    # bold/italic/strike runs, a numbered (bullet) list, a hyperlink
    # resolved through word/_rels/document.xml.rels, and a 2x2 table.
    path = os.path.join(OUT_DIR, "sample.docx")
    _write_zip(
        path,
        {
            "[Content_Types].xml": DOC_CONTENT_TYPES,
            "_rels/.rels": DOC_ROOT_RELS,
            "word/document.xml": DOC_DOCUMENT,
            "word/_rels/document.xml.rels": DOC_RELS,
        },
    )
    print("wrote", path)

    # Truncated zip — still has the PK header, so it passes the input sniff
    # but the archive cannot be read.
    with open(path, "rb") as f:
        full = f.read()
    bad = os.path.join(OUT_DIR, "bad.docx")
    with open(bad, "wb") as f:
        f.write(full[: len(full) // 2])
    print("wrote", bad)

    # A valid zip that is not a .docx (no word/document.xml).
    not_docx = os.path.join(OUT_DIR, "not_a_docx.docx")
    _write_zip(not_docx, {"hello.txt": b"hello world"})
    print("wrote", not_docx)

    # Legacy binary .doc: OLE2 compound-file magic header + filler.
    legacy = os.path.join(OUT_DIR, "legacy.doc")
    with open(legacy, "wb") as f:
        f.write(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1" + b"\x00" * 24)
    print("wrote", legacy)


if __name__ == "__main__":
    make_png()
    make_pdf()
    make_docx_fixtures()
