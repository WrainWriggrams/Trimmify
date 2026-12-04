"""Compact (SRVGGNet) weights -> small opset 11 ONNX file. Sources: a .pth state dict or another .onnx."""
import sys, site; sys.path.append(site.getusersitepackages())
import struct, zipfile, pickle, collections, numpy as np

# ---- reading a .pth without torch (nothing in it is executed)
def read_pth(path):
    z = zipfile.ZipFile(path); root = z.namelist()[0].split('/')[0]
    types = {'FloatStorage': np.float32, 'HalfStorage': np.float16}
    class U(pickle.Unpickler):
        def find_class(self, m, n):
            if n in types and m == 'torch': return types[n]
            if n == '_rebuild_tensor_v2':
                return lambda st, off, size, stride, *r: (st, off, size, stride)
            if n == 'OrderedDict': return collections.OrderedDict
            raise pickle.UnpicklingError(f'{m}.{n}')
        def persistent_load(self, pid):
            return np.frombuffer(z.read(f'{root}/data/{pid[2]}'), pid[1])
    d = U(z.open(f'{root}/data.pkl')).load()
    d = d.get('params_ema') or d.get('params') or d
    return {k: np.array(st[off:off+int(np.prod(size))]).reshape(size).astype(np.float32) for k, (st, off, size, stride) in d.items()}

# ---- protobuf
def vint(n):
    out = b''
    while True:
        b = n & 127; n >>= 7
        out += bytes([b | (128 if n else 0)])
        if not n: return out
def F(i, v):
    if isinstance(v, int): return vint(i << 3) + vint(v)
    if isinstance(v, str): v = v.encode()
    return vint(i << 3 | 2) + vint(len(v)) + v
def ints(name, v): return F(5, F(1, name) + b''.join(F(8, x) for x in v) + F(20, 7))
def i1(name, v): return F(5, F(1, name) + F(3, v) + F(20, 2))
def st(name, v): return F(5, F(1, name) + F(4, v) + F(20, 3))
def node(op, ins, outs, *attrs): return F(1, b''.join(F(1, x) for x in ins) + b''.join(F(2, x) for x in outs) + F(4, op) + b''.join(attrs))
def tensor(name, a, t): return F(5, b''.join(F(1, int(x)) for x in a.shape) + F(2, t) + F(8, name) + F(9, a.tobytes()))
def value(i, name, t, dims):
    shape = b''.join(F(1, F(2, d) if isinstance(d, str) else F(1, d)) for d in dims)
    return F(i, F(1, name) + F(2, F(1, F(1, t) + F(2, shape))))

def read_onnx(path):
    def fields(b):
        p = 0
        def v():
            nonlocal p
            n = k = 0
            while True:
                c = b[p]; p += 1; n |= (c & 127) << k; k += 7
                if c < 128: return n
        while p < len(b):
            t = v(); w = t & 7
            if w == 0: yield t >> 3, v()
            elif w == 2:
                l = v(); yield t >> 3, b[p:p+l]; p += l
            elif w == 5: yield t >> 3, b[p:p+4]; p += 4
            else: raise ValueError(w)
    # PyTorch wrote the weights as Constant nodes, in the order they are used.
    tensors = []
    graph = [x for i, x in fields(open(path, 'rb').read()) if i == 7][0]
    for i, n in fields(graph):
        if i != 1: continue
        n = list(fields(n))
        if (4, b'Constant') not in n: continue
        t = list(fields([y for j, y in fields([x for k, x in n if k == 5][0]) if j == 5][0]))
        raw = [y for j, y in t if j == 9]
        if (2, 1) in t and raw: tensors.append(np.frombuffer(raw[0], np.float32).reshape([y for j, y in t if j == 1]))
    out, n = {}, 0
    for t in tensors:
        if t.ndim == 4: out[f'body.{n}.weight'] = t; n += 1
        elif t.ndim == 1 and len(t) > 1 and f'body.{n-1}.bias' not in out: out[f'body.{n-1}.bias'] = t
        elif t.ndim == 3: out[f'body.{n}.weight'] = t.reshape(-1); n += 1
    return out

def compact(sd, scale, out, half=True, to2=True):
    """sd: convs and prelus of a Compact network. In and out: 0..1 planes in G, B, R order, as ffmpeg's gbrp."""
    T, np_t = (10, np.float16) if half else (1, np.float32)
    order = [1, 2, 0]                                   # G B R out of R G B
    idx = sorted({int(k.split('.')[1]) for k in sd if k.startswith('body.')})
    layers = [(sd[f'body.{i}.weight'], sd.get(f'body.{i}.bias')) for i in idx]
    s = 2 if to2 else scale
    one = lambda name, v: tensor(name, np.array(v, np_t), T)
    inits = nodes = b''
    x = 'input'
    for j, (w, b) in enumerate(layers):
        o = f'x{j}'
        if w.ndim == 4:
            if j == 0: w = w[:, order]
            if j == len(layers) - 1:
                n = scale // s                          # the mean of n x n pixels, taken before they are made
                w = w.reshape(3, s, n, s, n, *w.shape[1:]).mean((2, 4))[order].reshape(3*s*s, *w.shape[1:])
                b = b.reshape(3, s, n, s, n).mean((2, 4))[order].reshape(-1)
            inits += tensor(f'w{j}', w.astype(np_t), T) + tensor(f'b{j}', b.astype(np_t), T)
            nodes += node('Conv', [x, f'w{j}', f'b{j}'], [o], ints('kernel_shape', [3, 3]), ints('pads', [1, 1, 1, 1]))
        else:
            inits += tensor(f'w{j}', w.reshape(-1, 1, 1).astype(np_t), T)
            nodes += node('PRelu', [x, f'w{j}'], [o])
        x = o
    # The enlarged input is added before the pixels are rearranged: every channel repeated s * s times.
    rep = np.zeros((3*s*s, 3, 1, 1), np_t)
    for r in range(3*s*s): rep[r, r // (s*s)] = 1
    inits += tensor('rep', rep, T)
    nodes += node('Conv', ['input', 'rep'], ['r0'], ints('kernel_shape', [1, 1])) + node('Add', [x, 'r0'], ['sum'])
    nodes += node('DepthToSpace', ['sum'], ['output'], i1('blocksize', s), st('mode', 'CRD'))
    graph = nodes + F(2, 'sr') + inits + value(11, 'input', T, [1, 3, 'h', 'w']) + value(12, 'output', T, [1, 3, 'h2', 'w2'])
    open(out, 'wb').write(F(1, 6) + F(2, 'trimmify') + F(7, graph) + F(8, F(1, '') + F(2, 11)))

if __name__ == '__main__':
    d = sys.argv[1]
    sd = read_pth(f'{d}/realesr-general-x4v3.pth'); compact(sd, 4, f'{d}/sharp.onnx'); compact(sd, 4, f'{d}/sharp32.onnx', half=False)
    sd = read_onnx(f'{d}/compact.onnx'); print([(k, v.shape) for k, v in sd.items()][:4], len(sd))
    compact(sd, 2, f'{d}/natural.onnx'); compact(sd, 2, f'{d}/natural32.onnx', half=False)
