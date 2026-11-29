"""Derive the app mark from the exact supplied board. Requires Pillow."""
from pathlib import Path
import hashlib, re, xml.etree.ElementTree as ET
from PIL import Image, ImageDraw
root = Path(__file__).resolve().parent.parent
source = root / "assets/yap.svg"
assert hashlib.sha256(source.read_bytes()).hexdigest() == "3af81250d0f99fba2fd55bdd4d1af9413c9931078c1dda973225df11bb1b9f80"
nodes = list(ET.fromstring(source.read_bytes()))
index = next(i for i,n in enumerate(nodes) if n.tag.endswith("rect") and n.get("width")=="56" and n.get("fill")=="#A6FF00")
rect, glyph = nodes[index:index+2]
assert glyph.tag.endswith("path") and glyph.get("fill")=="black"
x,y,w = float(rect.get("x")),float(rect.get("y")),float(rect.get("width"))
d = glyph.get("d")
svg = f'<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="{x:g} {y:g} {w:g} {w:g}">\n'
svg += f'<rect x="{x:g}" y="{y:g}" width="56" height="56" rx="14" fill="#A6FF00"/>\n<path d="{d}" fill="black"/>\n</svg>\n'
(root/"assets/yap-icon.svg").write_text(svg,encoding="utf-8")
# This artwork uses only absolute M/L/H/V/C/Z. Flatten its exact cubic segments
# at high resolution, then antialias. No substitute font or redrawn glyph.
tokens=re.findall(r"[A-Za-z]|-?\d*\.?\d+(?:[eE][-+]?\d+)?",d)
i=0; points=[]; cursor=(0.,0.); command=None
def number():
    global i
    v=float(tokens[i]); i+=1; return v
while i<len(tokens):
    if tokens[i].isalpha(): command=tokens[i]; i+=1
    if command=="Z": break
    if command in ("M","L"):
        cursor=(number(),number()); points.append(cursor)
        if command=="M": command="L"
    elif command=="H": cursor=(number(),cursor[1]); points.append(cursor)
    elif command=="V": cursor=(cursor[0],number()); points.append(cursor)
    elif command=="C":
        p0=cursor; p1=(number(),number()); p2=(number(),number()); p3=(number(),number())
        for k in range(1,65):
            t=k/64; a=1-t
            points.append(tuple(a**3*p0[j]+3*a*a*t*p1[j]+3*a*t*t*p2[j]+t**3*p3[j] for j in (0,1)))
        cursor=p3
    else: raise ValueError(command)
size=1024; scale=size/w
im=Image.new("RGBA",(size,size)); draw=ImageDraw.Draw(im)
draw.rounded_rectangle((0,0,size-1,size-1),radius=14*scale,fill="#A6FF00")
draw.polygon([((px-x)*scale,(py-y)*scale) for px,py in points],fill="black")
im=im.resize((256,256),Image.Resampling.LANCZOS)
im.save(root/"assets/yap-icon.png")
im.resize((32,32),Image.Resampling.LANCZOS).save(root/"assets/icon-32.png")
im.save(root/"assets/icon.ico",sizes=[(16,16),(24,24),(32,32),(48,48),(64,64),(128,128),(256,256)])
print("Derived exact board glyph, black / #A6FF00; source SVG unchanged")
