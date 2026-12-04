"""Draws icon.ico: a play triangle between two trim handles. Needs numpy."""
import zlib, struct, sys, os, numpy as np

def draw(n):
    S = 8 if n < 128 else 4
    N = n * S
    y, x = (np.mgrid[0:N, 0:N] + .5) / N * 100            # a 100 x 100 drawing
    def box(x0, y0, x1, y1, r):
        cx, cy, hx, hy = (x0+x1)/2, (y0+y1)/2, (x1-x0)/2-r, (y1-y0)/2-r
        dx, dy = np.abs(x-cx)-hx, np.abs(y-cy)-hy
        return np.hypot(np.maximum(dx,0), np.maximum(dy,0)) + np.minimum(np.maximum(dx,dy),0) - r
    img = np.zeros((N, N, 4))
    def paint(d, rgb, a=1.):
        m = (d < 0) * a
        img[..., :3] = np.where((m > 0)[..., None], np.asarray(rgb)*m[...,None] + img[..., :3]*(1-m[...,None]), img[..., :3])
        img[..., 3] = np.maximum(img[..., 3], m)
    px = 100 / n                                          # whole pixels stay sharp
    snap = lambda v: round(v / px) * px
    t = (y / 100)[..., None]
    edge = max(snap(2), 0 if n < 24 else px) if n >= 48 else 0
    paint(box(0, 0, 100, 100, 23), (np.array([70,62,50])*(1-t) + np.array([38,34,28])*t))
    paint(box(edge, edge, 100-edge, 100-edge, 23-edge), (np.array([44,40,33])*(1-t) + np.array([20,19,17])*t))
    gold = np.array([236,207,160])*(1-t) + np.array([206,168,112])*t
    w, l = max(snap(8.5), px*2), snap(15)
    l = max(l, w + px)
    L, T, R, B = snap(15), snap(21), 100-snap(15), 100-snap(21)
    r = w*.35 if n >= 32 else 0
    for a, b in ((L, L+w), (R-w, R)):
        paint(box(a, T, b, B, r), gold)
    for yy in (T, B-w):
        paint(box(L, yy, L+l, yy+w, r), gold); paint(box(R-l, yy, R, yy+w, r), gold)
    # Play triangle with rounded corners, its weight in the middle.
    rad = 4 if n >= 24 else 2
    P = np.array([[39, 31.], [39, 69.], [70, 50.]]) + [[rad*.7, rad*.9], [rad*.7, -rad*.9], [-rad, 0]]
    d = np.full((N, N), 1e9); inside = np.ones((N, N), bool)
    for i in range(3):
        a, b = P[i], P[(i+1) % 3]; e = b-a
        u = np.clip(((x-a[0])*e[0] + (y-a[1])*e[1]) / (e@e), 0, 1)
        d = np.minimum(d, np.hypot(x-a[0]-u*e[0], y-a[1]-u*e[1]))
        inside &= (e[0]*(y-a[1]) - e[1]*(x-a[0])) <= 0
    paint(np.where(inside, -d, d) - rad, (250, 245, 236))
    img[..., :3] *= img[..., 3:]
    img = img.reshape(n, S, n, S, 4).mean((1, 3))
    img[..., :3] /= np.maximum(img[..., 3:], 1e-9)
    img[..., 3] *= 255
    return np.clip(img.round(), 0, 255).astype(np.uint8)

def png(a):
    n = len(a)
    raw = b''.join(b'\0' + row.tobytes() for row in a)
    c = lambda k, d: struct.pack('>I', len(d)) + k + d + struct.pack('>I', zlib.crc32(k + d))
    return b'\x89PNG\r\n\x1a\n' + c(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 6, 0, 0, 0)) + c(b'IDAT', zlib.compress(raw, 9)) + c(b'IEND', b'')

def bmp(a):
    n = len(a)
    bgra = a[::-1, :, [2, 1, 0, 3]].tobytes()
    return struct.pack('<IiiHHIIiiII', 40, n, 2*n, 1, 32, 0, len(bgra), 0, 0, 0, 0) + bgra + bytes(((n+31)//32*4)*n)

here = os.path.dirname(os.path.abspath(__file__))
parts = []
for n in (16, 20, 24, 32, 40, 48, 64, 128, 256):
    a = draw(n)
    if len(sys.argv) > 1: open(f'{sys.argv[1]}/icon{n}.png', 'wb').write(png(a))
    parts.append((n, png(a) if n == 256 else bmp(a)))
at = 6 + 16*len(parts); head = struct.pack('<HHH', 0, 1, len(parts))
for n, d in parts:
    head += struct.pack('<BBBBHHII', n % 256, n % 256, 0, 0, 1, 32, len(d), at); at += len(d)
open(os.path.join(here, 'icon.ico'), 'wb').write(head + b''.join(d for _, d in parts))
