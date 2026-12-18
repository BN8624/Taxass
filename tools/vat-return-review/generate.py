"""Development only; never runs in Taxass. All entries and identifiers are invented.
Usage: python generate.py <official-blank-20260320.pdf> <synthetic-raw.xlsx> <out>
The blank is Form 21 published by 국가법령정보센터, not a WEHAGO print sample.
See README in this directory for the source checksum and commands.
"""
import hashlib
import io
import sys
from pathlib import Path
import fitz
import openpyxl
from fontTools import subset
from fontTools.ttLib import TTFont

blank, raw, out = map(Path, sys.argv[1:4])
assert hashlib.sha256(blank.read_bytes()).hexdigest() == "ac3b79cb92d74a8c251aba7a0095671769310fda6e932c64f76e4a356c69e3e0"
out.mkdir(parents=True, exist_ok=True)
book = openpyxl.load_workbook(raw)
s = book["집계표"]
col = next(c.column for c in s[3] if c.value == "요약")
rows = {s.cell(r, col).value:r for r in range(4,s.max_row+1)}
for r in rows.values():
    for offset in (1,2):
        c=s.cell(r,col+offset)
        if c.fill.fgColor.type=="rgb" and c.fill.fgColor.rgb.endswith("C6EFCE") and c.value is None:
            c.value=0
def setval(label, offset, n): s.cell(rows[label],col+offset).value=n
setval("의제",2,2500);setval("공통매입 면세사업분",1,5000);setval("공통매입 면세사업분",2,500)
setval("택시 경감세액",2,2000);setval("경감·공제세액",2,700);setval("예정 고지세액",2,1000);setval("가산세",2,100)
book.save(out/"finalized.xlsx")

# Subset an OFL font for synthetic company names only; retain original CFF glyph IDs.
src_font=Path("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc")
font=TTFont(src_font,fontNumber=1)
opts=subset.Options();opts.retain_gids=True
sub=subset.Subsetter(options=opts);sub.populate(text="가상사다른");sub.subset(font)
fontfile=io.BytesIO();font.save(fontfile);fontdata=fontfile.getvalue()
values={n:[0,0] for n in range(1,31)}
for n,amount in {1:(1000000,100000),9:(1000000,100000),10:(300000,30000),15:(160000,13500),
                 16:(460000,43500),17:(5000,500),18:(455000,43000),19:(0,2700),21:(0,2700),
                 24:(0,1000),29:(0,100),30:(0,53400)}.items():values[n]=list(amount)
def make(filename,*,delta=0,company="가상상사",month=3,half=1,year=2026,unread=False,refund=False,duplicate=False,scan=False):
    source=fitz.open(blank)
    doc=fitz.open();doc.insert_pdf(source, from_page=0,to_page=0)
    p=doc[0]
    def text(x,y,t,sz=7.5):
        p.insert_text((x,y),t,fontsize=sz,fontname="helv")
    def right(x,y,t,sz=8):
        text(x-fitz.get_text_length(t,fontname="helv",fontsize=sz),y,t,sz)
    # Tick in one of the printed boxes. All form labels and rules belong to the official blank.
    text(253.4,83.6,"V",11)
    for x,t in [(115,str(year)),(148,str(half)),(177,"1"),(197,"1"),(225,str(month)),(246,"31")]:
        right(x,152.6,t,7.7)
    p.insert_font(fontname="SyntheticKR",fontbuffer=fontdata)
    p.insert_text((145,166.9),company,fontname="SyntheticKR",fontsize=8)
    # Deliberately invalid business ID. No actual taxpayer identifiers are used.
    for x,c in zip([413,424,435,455,466,486,497,507,517,527],"0000000000"):
        text(x,167,c)
    anchors={}
    import re
    for x,y,x1,y1,w,*_ in p.get_text("words"):
        m=re.search(r"\((\d+)\)$",w)
        if m and (240 < x1 < 263 or (int(m[1])==30 and x>380)) and y<620:
            anchors[int(m[1])]=y1-1.27
    assert len(anchors)==30,anchors
    for n,(supply,tax) in values.items():
        y=anchors[n]
        if n<=18 and n not in [8,11]:
            right(371,y,f"{supply:,}",8)
        if n==30:tax=(-400 if refund else tax)+delta
        if not (n==29 and unread):right(527,y,f"{tax:,}",8)
    text(62,39,"SYNTHETIC TEST / NOT FOR FILING / TAXASS",9)
    right(527,469.4,"57,000",8)
    if duplicate:doc.fullcopy_page(0)
    if scan:
        im=p.get_pixmap(matrix=fitz.Matrix(1.25,1.25),alpha=False)
        width,height=p.rect.width,p.rect.height
        doc=fitz.open();sp=doc.new_page(width=width,height=height);sp.insert_image(sp.rect,pixmap=im)
    doc.set_metadata({"title":"SYNTHETIC TEST / NOT FOR FILING"})
    doc.save(out/filename,deflate=True,garbage=4,no_new_id=True)
make("return.pdf")
make("one-won.pdf",delta=1)
make("other-name.pdf",company="다른상사")
if "--extended" in sys.argv[4:]:
    make("only-image.pdf",scan=True)
    make("wrong-year.pdf",year=2025)
    make("refund.pdf",refund=True)
    make("blank-penalty.pdf",unread=True)
    make("duplicate-body.pdf",duplicate=True)

