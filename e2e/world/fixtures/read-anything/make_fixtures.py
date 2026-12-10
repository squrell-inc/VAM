#!/usr/bin/env python3
"""Makes the small, deterministic document fixtures for the read-anything scenarios.

Run: python3 make_fixtures.py   (writes next to this script, plus manifest.txt with sizes,
sha256 and base64 for inlining in scenario mock args).
Needs reportlab, pypdf, python-docx, python-pptx, openpyxl.
"""
import base64, datetime as dt, hashlib, io, os, struct, zipfile, zlib

HERE = os.path.dirname(os.path.abspath(__file__))
FIXED = dt.datetime(2026, 1, 1, 0, 0, 0)


def out(name, data):
    with open(os.path.join(HERE, name), "wb") as f:
        f.write(data)
    return data


def pdf_pages(texts, image_only=()):
    from reportlab.pdfgen import canvas
    from reportlab.lib.utils import ImageReader
    from PIL import Image
    buf = io.BytesIO()
    c = canvas.Canvas(buf, invariant=1, pageCompression=0)
    c.setTitle("Fixture report")
    for i, t in enumerate(texts, 1):
        if i in image_only:
            img = Image.new("L", (40, 40), 128)
            c.drawImage(ImageReader(img), 100, 600, 100, 100)
        else:
            c.drawString(72, 720, t)
        c.bookmarkPage(f"p{i}")
        c.showPage()
    return c, buf


def make_pdf3():
    from pypdf import PdfReader, PdfWriter
    c, buf = pdf_pages(["Alpha page one text: quarterly revenue grew.",
                        "Bravo page two text: churn fell in the spring.",
                        "Charlie page three text: hiring plan for autumn."])
    c.save()
    r = PdfReader(io.BytesIO(buf.getvalue()))
    w = PdfWriter()
    for p in r.pages:
        w.add_page(p)
    w.add_outline_item("Revenue overview", 0)
    w.add_outline_item("Churn analysis", 1)
    w.add_metadata({"/Title": "Fixture report", "/Producer": "vam-fixtures", "/CreationDate": "D:20260101000000Z"})
    w._ID = None
    b = io.BytesIO()
    w.write(b)
    return b.getvalue()


def make_pdf_imageonly():
    from pypdf import PdfReader, PdfWriter
    c, buf = pdf_pages(["Delta page one has real text.", "", ], image_only=(2,))
    c.save()
    r = PdfReader(io.BytesIO(buf.getvalue()))
    w = PdfWriter()
    for p in r.pages:
        w.add_page(p)
    w.add_metadata({"/Producer": "vam-fixtures", "/CreationDate": "D:20260101000000Z"})
    b = io.BytesIO()
    w.write(b)
    return b.getvalue()


def make_encrypted(pdf):
    from pypdf import PdfReader, PdfWriter
    r = PdfReader(io.BytesIO(pdf))
    w = PdfWriter()
    for p in r.pages:
        w.add_page(p)
    w.encrypt(user_password="secret", owner_password="owner", algorithm="RC4-128")
    b = io.BytesIO()
    w.write(b)
    return b.getvalue()


def fix_zip_dates(data, drop=()):
    zin = zipfile.ZipFile(io.BytesIO(data))
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w", zipfile.ZIP_DEFLATED) as z:
        for n in zin.namelist():
            if n in drop:
                continue
            zi = zipfile.ZipInfo(n, (2026, 1, 1, 0, 0, 0))
            zi.compress_type = zipfile.ZIP_DEFLATED
            data_n = zin.read(n)
            if n.endswith(".rels") and drop:
                import re
                for d_ in drop:
                    data_n = re.sub(rb"<Relationship [^>]*Target=\"[^\"]*" + re.escape(os.path.basename(d_).encode()) + rb"\"[^>]*/>", b"", data_n)
            if n == "docProps/core.xml":
                import re
                data_n = re.sub(rb"(<dcterms:(?:created|modified)[^>]*>)[^<]*", rb"\g<1>2026-01-01T00:00:00Z", data_n)
            z.writestr(zi, data_n)
    return b.getvalue()


def make_docx():
    """Hand-rolled minimal DOCX (python-docx's template is ~36 KiB)."""
    ns = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
    def p(text, style=None):
        st = f'<w:pPr><w:pStyle w:val="{style}"/></w:pPr>' if style else ""
        return f"<w:p>{st}<w:r><w:t>{text}</w:t></w:r></w:p>"
    rows = [("Team", "Spend"), ("Platform", "120"), ("Growth", "80")]
    tbl = '<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/></w:tblPr><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid>'
    for r in rows:
        tbl += "<w:tr>" + "".join(f"<w:tc>{p(c)}</w:tc>" for c in r) + "</w:tr>"
    tbl += "</w:tbl>"
    body = p("Budget summary", "Heading1") + p("The budget memo below lists spend per team.") + tbl + p("")
    doc = f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {ns}><w:body>{body}</w:body></w:document>'
    styles = (f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles {ns}>'
              '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
              '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>'
              '<w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>'
              '<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/></w:style></w:styles>')
    ct = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
          '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
          '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
          '<Default Extension="xml" ContentType="application/xml"/>'
          '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
          '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
          '<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>')
    rels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>')
    drels = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
             '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
             '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>')
    core = ('<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" '
            'xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" '
            'xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>Fixture memo</dc:title><dc:creator>vam-fixtures</dc:creator>'
            '<dcterms:created xsi:type="dcterms:W3CDTF">2026-01-01T00:00:00Z</dcterms:created></cp:coreProperties>')
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w", zipfile.ZIP_DEFLATED) as z:
        for n, t in (("[Content_Types].xml", ct), ("_rels/.rels", rels), ("word/document.xml", doc),
                     ("word/_rels/document.xml.rels", drels), ("word/styles.xml", styles), ("docProps/core.xml", core)):
            zi = zipfile.ZipInfo(n, (2026, 1, 1, 0, 0, 0))
            zi.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(zi, t)
    return b.getvalue()


def save(obj):
    b = io.BytesIO()
    obj.save(b)
    return b.getvalue()


def make_pptx():
    from pptx import Presentation
    p = Presentation()
    p.core_properties.created = p.core_properties.modified = FIXED
    p.core_properties.title = "Fixture deck"
    p.core_properties.author = "vam-fixtures"
    titles = ["Kickoff slide", "Roadmap slide", "Wrap-up slide"]
    for i, t in enumerate(titles, 1):
        s = p.slides.add_slide(p.slide_layouts[1])
        s.shapes.title.text = t
        s.placeholders[1].text = f"Body text of slide {i}"
        if i == 2:
            s.notes_slide.notes_text_frame.text = "Speaker note: mention the Lisbon launch."
    for lay in list(p.slide_layouts):
        if lay != p.slides[0].slide_layout:
            p.slide_layouts.remove(lay)
    return fix_zip_dates(save(p), drop=("docProps/thumbnail.jpeg", "ppt/printerSettings/printerSettings1.bin"))


def make_xlsx():
    import openpyxl
    wb = openpyxl.Workbook()
    wb.properties.created = wb.properties.modified = FIXED
    ws = wb.active
    ws.title = "Q3"
    ws.append(["Region", "Units", "Revenue"])
    for i in range(1, 121):
        ws.append([f"R{i:03d}", i, i * 10])
    n = wb.create_sheet("Notes")
    n.append(["Note"])
    n.append(["Figures are illustrative."])
    return fix_zip_dates(save(wb))


def make_zip():
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w", zipfile.ZIP_DEFLATED) as z:
        for n, t in (("a.txt", b"alpha\n"), ("b.txt", b"bravo\n")):
            zi = zipfile.ZipInfo(n, (2026, 1, 1, 0, 0, 0))
            zi.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(zi, t)
    return b.getvalue()


def make_photo(w=3000, h=2000):
    """3000x2000 PNG, 2-bit palette, four flat colour blocks (about 5 KiB), deterministic."""
    colours = [(200, 30, 30), (30, 160, 60), (30, 60, 200), (230, 200, 40)]
    def row(top):
        px = [(top * 2) + (x * 2 // w) for x in range(w)]
        bits = bytearray()
        for i in range(0, w, 4):
            b = 0
            for p in px[i:i + 4]:
                b = (b << 2) | p
            bits.append(b)
        return b"\x00" + bytes(bits)

    raw = b"".join(row(y * 2 // h) for y in range(h))

    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", w, h, 2, 3, 0, 0, 0)
    plte = b"".join(bytes(c) for c in colours)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"PLTE", plte)
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def main():
    pdf3 = make_pdf3()
    files = {
        "report.pdf": pdf3,
        "memo.docx": make_docx(),
        "deck.pptx": make_pptx(),
        "archive.zip": make_zip(),
        "sales.xlsx": make_xlsx(),
        "truncated.pdf": pdf3[: len(pdf3) // 2],
        "locked.pdf": make_encrypted(pdf3),
        "scan.pdf": make_pdf_imageonly(),
        "photo.png": make_photo(),
    }
    lines = []
    for n, d in files.items():
        out(n, d)
        lines.append(f"{n}\t{len(d)}\t{hashlib.sha256(d).hexdigest()}\t{base64.b64encode(d).decode()}")
    with open(os.path.join(HERE, "manifest.txt"), "w") as f:
        f.write("# name, bytes, sha256, base64\n" + "\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
