"""生成托盘/打包图标：暖纸底深色圆角方块 + 三颗板块色圆点（纯 stdlib，无第三方依赖）。"""
import struct, zlib, os

def make_png(path, size):
    px = bytearray(size * size * 4)
    # 设计参数
    bg = (247, 246, 243, 255)        # 暖纸 --bg
    dark = (41, 37, 36, 255)         # --t1
    dots = [(91, 141, 239), (232, 131, 58), (93, 187, 106)]  # 程序/美术/关卡
    m = size * 0.14                  # 外边距
    r = size * 0.22                  # 方块圆角
    x0, y0, x1, y1 = m, m, size - m, size - m

    def in_round_rect(x, y):
        if x0 + r <= x <= x1 - r or y0 + r <= y <= y1 - r:
            return x0 <= x <= x1 and y0 <= y <= y1
        for cx, cy in ((x0+r, y0+r), (x1-r, y0+r), (x0+r, y1-r), (x1-r, y1-r)):
            if (x-cx)**2 + (y-cy)**2 <= r*r:
                return True
        return False

    dot_r = size * 0.07
    dot_y = size * 0.5
    dot_xs = [size*0.32, size*0.5, size*0.68]

    for y in range(size):
        for x in range(size):
            i = (y * size + x) * 4
            color = (0, 0, 0, 0)
            if in_round_rect(x, y):
                color = dark
            for k, dx in enumerate(dot_xs):
                if (x-dx)**2 + (y-dot_y)**2 <= dot_r*dot_r:
                    color = (*dots[k], 255)
            px[i:i+4] = bytes(color)

    def chunk(tag, data):
        c = tag + data
        return struct.pack(">I", len(data)) + c + struct.pack(">I", zlib.crc32(c))

    raw = b"".join(b"\x00" + bytes(px[y*size*4:(y+1)*size*4]) for y in range(size))
    png = (b"\x89PNG\r\n\x1a\n"
           + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(raw, 9))
           + chunk(b"IEND", b""))
    with open(path, "wb") as f:
        f.write(png)
    return png

def make_ico(path, png32, png256):
    # ICO 内嵌 PNG（Vista+ 支持）
    header = struct.pack("<HHH", 0, 1, 2)
    e1 = struct.pack("<BBBBHHII", 32, 32, 0, 0, 1, 32, len(png32), 6 + 16*2)
    e2 = struct.pack("<BBBBHHII", 0, 0, 0, 0, 1, 32, len(png256), 6 + 16*2 + len(png32))
    with open(path, "wb") as f:
        f.write(header + e1 + e2 + png32 + png256)

out = os.path.join(os.path.dirname(__file__), "..", "src-tauri", "icons")
os.makedirs(out, exist_ok=True)
p32 = make_png(os.path.join(out, "32x32.png"), 32)
p128 = make_png(os.path.join(out, "128x128.png"), 128)
p256 = make_png(os.path.join(out, "128x128@2x.png"), 256)
make_png(os.path.join(out, "icon.png"), 256)
make_ico(os.path.join(out, "icon.ico"), p32, p256)
print("icons generated:", os.listdir(out))
