"""Generate barcode/QR fixtures for the /barcode/scan tests.

Run with the venv that has pillow, qrcode, python-barcode and fpdf:
    tests/fixvenv/bin/python tests/gen_barcode_fixtures.py

Produces (into tests/fixtures/):
    barcode_ean13.png    EAN-13  (2000000000000)
    barcode_code128.png  Code-128 ("DOCWORKS-128")
    barcode_qr.png       QR ("https://docworks.local/barcode")
    barcode_sample.pdf   2 pages; a QR code on page 2
"""
import os
import io

from PIL import Image
import qrcode
import barcode
from barcode.writer import ImageWriter
from fpdf import FPDF

OUT = os.path.join(os.path.dirname(__file__), "fixtures")
os.makedirs(OUT, exist_ok=True)


def ean13():
    e = barcode.get_barcode_class("ean13")
    img = e("200000000000", writer=ImageWriter()).write(
        os.path.join(OUT, "barcode_ean13.png"), dict(height=200))
    print("wrote", img)


def code128():
    c = barcode.get_barcode_class("code128")
    img = c("DOCWORKS-128", writer=ImageWriter()).write(
        os.path.join(OUT, "barcode_code128.png"), dict(height=200))
    print("wrote", img)


def qr():
    q = qrcode.QRCode(box_size=8, border=4)
    q.add_data("https://docworks.local/barcode")
    q.make(fit=True)
    img = q.make_image(fill_color="black", back_color="white").convert("L")
    img.save(os.path.join(OUT, "barcode_qr.png"))
    print("wrote", "barcode_qr.png")


def pdf_with_qr():
    """A 2-page PDF; the QR code is embedded on page 2."""
    qr = qrcode.QRCode(box_size=8, border=4)
    qr.add_data("https://docworks.local/page2")
    qr.make(fit=True)
    qimg = qr.make_image(fill_color="black", back_color="white").convert("L")
    png = os.path.join(OUT, "_tmp_qr.png")
    qimg.save(png)

    pdf = FPDF()
    pdf.add_page()
    pdf.set_font("Helvetica", size=20)
    pdf.cell(0, 10, "DocWorks barcode sample, page 1")
    pdf.add_page()
    pdf.image(png, 60, 60, w=90, h=90)
    pdf.output(os.path.join(OUT, "barcode_sample.pdf"))
    os.remove(png)
    print("wrote", "barcode_sample.pdf")


if __name__ == "__main__":
    ean13()
    code128()
    qr()
    pdf_with_qr()
    print("done")
