import io
import json
import zipfile

from PIL import Image
from reportlab.lib.colors import red
from reportlab.pdfgen.canvas import Canvas

PROSE = (
    "The river rises in the northern hills and crosses three districts before it meets the sea.",
    "Volunteers read the gauges every morning and send the figures to the office in the old mill.",
    "In spring the meadows below the bridge flood for a week or two, which the farmers welcome.",
    "The oldest records in the archive describe a drought that lasted from April until October.",
    "A small museum beside the lock explains how the boats were lifted and what they carried.",
)


def article(title: str, *paragraphs: str, head: str = "") -> str:
    text = "".join(f"<p>{p}</p>\n" for p in (*paragraphs, *PROSE))
    return (
        f'<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>{title}</title>{head}</head>\n'
        f"<body><main><article><h1>{title}</h1>\n{text}</article></main></body></html>\n"
    )


def survey_pdf() -> bytes:
    file = io.BytesIO()
    canvas = Canvas(file, pagesize=(600, 800), invariant=True)
    canvas.drawString(50, 750, "River survey")
    for row, cells in enumerate([("Station", "Depth", "Flow"), ("Upper", "12.5", "3,200"), ("Lower", "8.25", "4,150")]):
        for column, cell in enumerate(cells):
            canvas.drawString(50 + 150 * column, 700 - 20 * row, cell)
    for line, sentence in enumerate(PROSE):
        canvas.drawString(50, 600 - 20 * line, sentence)
    canvas.showPage()
    canvas.drawString(50, 750, "The reservoir holds 4,521 cubic metres.")
    for line, sentence in enumerate(PROSE):
        canvas.drawString(50, 600 - 20 * line, sentence)
    canvas.showPage()
    canvas.setFillColor(red)
    canvas.rect(100, 100, 400, 600, fill=1)
    canvas.showPage()
    canvas.save()
    return file.getvalue()


def scanned_pdf() -> bytes:
    file = io.BytesIO()
    canvas = Canvas(file, pagesize=(600, 800), invariant=True)
    canvas.rect(100, 100, 400, 600, fill=1)
    canvas.save()
    return file.getvalue()


def red_left_blue_right(kind: str, width: int, height: int) -> bytes:
    image = Image.new("RGB", (width, height), (220, 20, 20))
    image.paste((20, 20, 220), (width // 2, 0, width, height))
    file = io.BytesIO()
    image.save(file, kind)
    return file.getvalue()


def notebook() -> str:
    cells = [
        {"cell_type": "markdown", "metadata": {}, "source": ["# Flow analysis\n", "We compare *two* stations."]},
        {
            "cell_type": "code",
            "execution_count": 1,
            "metadata": {},
            "source": ["flow = 3200\n", "print(flow * 2)"],
            "outputs": [{"name": "stdout", "output_type": "stream", "text": ["6400\n"]}],
        },
    ]
    return json.dumps({"cells": cells, "metadata": {}, "nbformat": 4, "nbformat_minor": 5})


def office_file() -> bytes:
    file = io.BytesIO()
    with zipfile.ZipFile(file, "w") as archive:
        archive.writestr(
            "[Content_Types].xml",
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Override PartName="/word/document.xml" ContentType='
            '"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
        )
        archive.writestr("word/document.xml", "<document>River survey</document>")
    return file.getvalue()


def archive() -> bytes:
    file = io.BytesIO()
    with zipfile.ZipFile(file, "w") as zipped:
        zipped.writestr("readings.csv", "day,flow\n1,3200\n")
    return file.getvalue()
