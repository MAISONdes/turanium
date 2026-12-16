"""Python 3 + Pillow. Run from any directory."""
from pathlib import Path
from io import BytesIO
from struct import pack
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent
SIZES = [16,20,24,32,40,48,64,96,128,256]

def design(n):
    small = n <= 24
    body = [64,10,192,10,246,64,246,174,164,246,92,246,10,174,10,64]
    yield '1B354E' if small else '081322', body
    if not small:
        yield '658699:273957', [67,16,189,16,240,67,240,171,162,240,94,240,16,171,16,67]
        yield '263C51:091223', [69,20,187,20,236,69,236,169,160,236,96,236,20,169,20,69]
        yield '355269:142038', [20,69,69,20,187,20,236,69,128,98]
        yield '204459:0C1B30', [20,99,128,139,96,236,20,169]
        yield '162D44:0C1628', [236,99,128,139,160,236,236,169]
        if n >= 64:
            yield 'A4D6DE', [16,67,67,16,189,16,69,19]
            yield '49708B', [16,171,94,237,162,240,94,240]
    if small:
        yield '46F5EC', [30,65,87,65,128,104,169,65,226,65,210,111,155,111,155,177,101,222,101,111,46,111]
        yield 'FFB441', [128,24,161,56,128,88,95,56]
    else:
        yield '88FFF1:10C8D9', [31,69,89,69,128,106,167,69,225,69,201,109,155,109,155,173,101,221,101,109,55,109]
        yield '2EE6E6:0086C2', [128,106,155,109,155,173,101,221]
        yield '5DFFF1:12C5D6', [101,109,128,106,101,221]
        yield '20B4CE', [31,69,101,109,55,109]
        yield '0FA5C6', [225,69,201,109,155,109]
        yield 'FFD879:FF862F', [128,29,157,56,128,83,99,56]
        if n >= 48:
            yield 'FFF2AD', [99,56,128,29,128,56]
            yield 'FFB032', [128,56,157,56,128,83]
            yield 'D4FFF8', [31,69,89,69,128,106,87,74]
            yield 'C3FFF7', [128,106,167,69,225,69,169,74]

def draw(n):
    scale = 8
    side = n*scale
    out = Image.new('RGBA',(side,side))
    defs, shapes = [], []
    for idx,(paint,p) in enumerate(design(n)):
        colors = paint.split(':')
        fill = '#'+colors[0]
        mask = Image.new('L',out.size)
        ImageDraw.Draw(mask).polygon([round(v*side/256) for v in p],255)
        if len(colors)==2:
            lo,hi = min(p[1::2]),max(p[1::2])
            defs.append(f'<linearGradient id="g{idx}" x2="0%" y2="100%"><stop stop-color="{fill}"/><stop offset="1" stop-color="#{colors[1]}"/></linearGradient>')
            a,b = [bytes.fromhex(c) for c in colors]
            strip = Image.new('RGB',(1,side))
            for y in range(side):
                t = min(1,max(0,(y*256/side-lo)/(hi-lo)))
                strip.putpixel((0,y),tuple(round(i+(j-i)*t) for i,j in zip(a,b)))
            layer = strip.resize(out.size,Image.Resampling.NEAREST).convert('RGBA')
            fill = f'url(#g{idx})'
        else:
            layer = fill
        out.paste(layer,(0,0,side,side),mask)
        points = ' '.join(map(str,p))
        shapes.append(f'<polygon fill="{fill}" points="{points}"/>')
    if n==256:
        svg = ['<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256">','<title>Turanium</title>','<defs>',*defs,'</defs>',*shapes,'</svg>']
        (ROOT/'turanium.svg').write_text('\n'.join(svg)+'\n',encoding='utf8')
    return out.resize((n,n),Image.Resampling.LANCZOS)

def main():
    frames = [draw(n) for n in SIZES]
    start = 6+16*len(frames)
    directory = pack('<HHH',0,1,len(frames))
    data = bytearray()
    for n,im in zip(SIZES,frames):
        buf = BytesIO()
        im.save(buf,'PNG')
        blob = buf.getvalue()
        directory += pack('<BBBBHHII',n%256,n%256,0,0,1,32,len(blob),start+len(data))
        data.extend(blob)
    path = ROOT/'turanium.ico'
    path.write_bytes(directory+data)
    icon = Image.open(path).ico
    assert icon.sizes()=={(n,n) for n in SIZES}
    w = sum(max(n,48)+20 for n in SIZES)+40
    sheet = Image.new('RGB',(w,640),'white')
    pen = ImageDraw.Draw(sheet)
    pen.rectangle((0,320,w,640),fill='black')
    font = ImageFont.load_default(size=14)
    x = 20
    for n,original in zip(SIZES,frames):
        im = icon.getimage((n,n))
        assert im.mode=='RGBA' and im.tobytes()==original.tobytes()
        width = max(n,48)+20
        cx = x+width//2
        for y,ink in [(0,'#445266'),(320,'#A6B7CA')]:
            sheet.paste(im,(cx-n//2,y+148-n//2),im)
            pen.text((cx,y+295),str(n),fill=ink,font=font,anchor='mm')
        x += width
    sheet.save(ROOT/'preview.png')
    print('ICO RGBA pixel match:',SIZES)
    print('Alpha >= 128:',frames[-1].getchannel('A').point(lambda v:255 if v>=128 else 0).getbbox())

if __name__=='__main__':
    main()
