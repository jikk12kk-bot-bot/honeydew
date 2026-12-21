# Honeydew's script prelude: what a piano-roll script sees before its own code runs (src/script/mod.rs). It runs in
# the script's globals; names starting with `_hd` are ours. RustPython runs it without the standard library, so
# `math` and `random` are small stand-ins written here.

import sys as _hd_sys

_hd_log = []


def print(*args, sep=" ", end="\n", file=None, flush=False):
    _hd_log.append(sep.join(str(a) for a in args) + end)


class Note:
    """A note: `key` 0-127 (60 = middle C), `start` and `length` in beats from the clip's start, `velocity` 0-1,
    `pan` -1 (left) to 1 (right), `slide` a slide note."""

    def __init__(self, key=60, start=0.0, length=1.0, velocity=0.8, pan=0.0, slide=False):
        self.key = key
        self.start = start
        self.length = length
        self.velocity = velocity
        self.pan = pan
        self.slide = slide

    @property
    def end(self):
        return self.start + self.length

    def copy(self, **changes):
        n = Note(self.key, self.start, self.length, self.velocity, self.pan, self.slide)
        for name, value in changes.items():
            if not hasattr(n, name):
                raise AttributeError("Note has no " + repr(name))
            setattr(n, name, value)
        return n

    def __repr__(self):
        return "Note(key=%d, start=%s, length=%s, velocity=%s)" % (
            int(self.key), _hd_num(self.start), _hd_num(self.length), _hd_num(self.velocity))

    def __eq__(self, other):
        return isinstance(other, Note) and _hd_key(self) == _hd_key(other)

    def __hash__(self):
        return hash(_hd_key(self))


def _hd_key(n):
    return (n.key, n.start, n.length, n.velocity, n.pan, n.slide)


def _hd_num(x):
    r = round(x, 4)
    return str(int(r)) if r == int(r) else str(r)


NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]


def note_name(key):
    """60 -> 'C4' (with middle C as C4)."""
    key = int(key)
    return NOTE_NAMES[key % 12] + str(key // 12 - 1)


def key_of(name):
    """'C4' -> 60, 'F#3' -> 54, 'Bb2' -> 46."""
    name = name.strip()
    letter = name[0].upper()
    if letter not in "CDEFGAB":
        raise ValueError("not a note name: " + repr(name))
    key = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}[letter]
    rest = name[1:]
    while rest and rest[0] in "#b":
        key += 1 if rest[0] == "#" else -1
        rest = rest[1:]
    octave = int(rest) if rest else 4
    return key + 12 * (octave + 1)


SCALES = {
    "major": [0, 2, 4, 5, 7, 9, 11],
    "minor": [0, 2, 3, 5, 7, 8, 10],
    "harmonic minor": [0, 2, 3, 5, 7, 8, 11],
    "dorian": [0, 2, 3, 5, 7, 9, 10],
    "phrygian": [0, 1, 3, 5, 7, 8, 10],
    "lydian": [0, 2, 4, 6, 7, 9, 11],
    "mixolydian": [0, 2, 4, 5, 7, 9, 10],
    "pentatonic": [0, 2, 4, 7, 9],
    "minor pentatonic": [0, 3, 5, 7, 10],
    "blues": [0, 3, 5, 6, 7, 10],
    "chromatic": list(range(12)),
}


def scale_keys(root="C", scale="major", low=0, high=127):
    """The keys from `low` to `high` in a scale on `root` (a key or a name: 'C', 'F#')."""
    root = (root if isinstance(root, int) else key_of(root + "0")) % 12
    steps = SCALES[scale] if isinstance(scale, str) else list(scale)
    return [k for k in range(int(low), int(high) + 1) if (k - root) % 12 in steps]


def snap_to_scale(key, root="C", scale="major"):
    """The nearest key in the scale, the lower one on a tie."""
    keys = scale_keys(root, scale, max(0, int(key) - 12), min(127, int(key) + 12))
    return min(keys, key=lambda k: (abs(k - key), k)) if keys else key


def _hd_module(name, source):
    module = type(_hd_sys)(name)
    exec(source, module.__dict__)
    _hd_sys.modules[name] = module
    return module


_hd_module("math", r'''
pi = 3.141592653589793
e = 2.718281828459045
tau = 6.283185307179586
inf = float("inf")
nan = float("nan")
_LN2 = 0.6931471805599453

def isnan(x): return x != x
def isinf(x): return x == inf or x == -inf
def isfinite(x): return not isnan(x) and not isinf(x)
def fabs(x): return float(abs(x))
def floor(x):
    i = int(x)
    return i - 1 if i > x else i
def ceil(x):
    i = int(x)
    return i + 1 if i < x else i
def trunc(x): return int(x)
def copysign(x, y): return abs(float(x)) if float(y) >= 0 else -abs(float(x))
def sqrt(x):
    if x < 0: raise ValueError("math domain error")
    return float(x) ** 0.5
def exp(x): return e ** float(x)
def pow(x, y): return float(x) ** float(y)
def hypot(*xs): return sqrt(sum(float(x) * x for x in xs))
def radians(x): return x * pi / 180.0
def degrees(x): return x * 180.0 / pi
def _cis(x): return complex(e) ** complex(0.0, float(x))
def sin(x): return _cis(x).imag
def cos(x): return _cis(x).real
def tan(x):
    z = _cis(x)
    return z.imag / z.real
def log(x, base=None):
    x = float(x)
    if x <= 0: raise ValueError("math domain error")
    k = 0
    while x > 1.5:
        x /= 2.0
        k += 1
    while x < 0.75:
        x *= 2.0
        k -= 1
    y = (x - 1.0) / (x + 1.0)
    y2, term, total, n = y * y, y, 0.0, 1
    while True:
        add = term / n
        if abs(add) < 1e-17: break
        total += add
        term *= y2
        n += 2
    r = k * _LN2 + 2.0 * total
    return r if base is None else r / log(base)
def log2(x): return log(x) / _LN2
def log10(x): return log(x) / 2.302585092994046
def atan(x):
    x = float(x)
    if x < 0: return -atan(-x)
    if x > 1: return pi / 2 - atan(1.0 / x)
    if x > 0.4142135623730951: return pi / 4 + atan((x - 1.0) / (x + 1.0))
    x2, term, total, n, sign = x * x, x, 0.0, 1, 1.0
    while abs(term / n) > 1e-17:
        total += sign * term / n
        term *= x2
        n += 2
        sign = -sign
    return total
def atan2(y, x):
    y, x = float(y), float(x)
    if x > 0: return atan(y / x)
    if x < 0: return atan(y / x) + (pi if y >= 0 else -pi)
    return pi / 2 if y > 0 else (-pi / 2 if y < 0 else 0.0)
def asin(x):
    if abs(x) > 1: raise ValueError("math domain error")
    return atan2(x, sqrt(1.0 - x * x))
def acos(x):
    if abs(x) > 1: raise ValueError("math domain error")
    return atan2(sqrt(1.0 - x * x), x)
def isclose(a, b, rel_tol=1e-09, abs_tol=0.0):
    return abs(a - b) <= max(rel_tol * max(abs(a), abs(b)), abs_tol)
def gcd(a, b):
    a, b = abs(int(a)), abs(int(b))
    while b: a, b = b, a % b
    return a
def factorial(n):
    r = 1
    for i in range(2, int(n) + 1): r *= i
    return r
def prod(xs, start=1):
    for x in xs: start *= x
    return start
''')

_hd_module("random", r'''
import math as _math
_M = (1 << 64) - 1

class Random:
    def __init__(self, a=None):
        self.seed(a)
    def seed(self, a=None):
        if a is None:
            a = _hd_entropy
        if not isinstance(a, int):
            h = 1469598103934665603
            for ch in str(a):
                h = ((h ^ ord(ch)) * 1099511628211) & _M
            a = h
        self._s = ((a & _M) ^ 0x9E3779B97F4A7C15) or 1
    def _next(self):
        x = self._s
        x ^= (x << 13) & _M
        x ^= x >> 7
        x ^= (x << 17) & _M
        self._s = x
        return x
    def random(self):
        return (self._next() >> 11) / 9007199254740992.0
    def uniform(self, a, b):
        return a + (b - a) * self.random()
    def randrange(self, start, stop=None, step=1):
        if stop is None:
            start, stop = 0, start
        n = len(range(start, stop, step))
        if n <= 0:
            raise ValueError("empty range for randrange()")
        return start + step * (self._next() % n)
    def randint(self, a, b):
        return self.randrange(a, b + 1)
    def choice(self, seq):
        if not len(seq):
            raise IndexError("cannot choose from an empty sequence")
        return seq[self._next() % len(seq)]
    def choices(self, population, weights=None, k=1):
        if weights is None:
            return [self.choice(population) for _ in range(k)]
        total = float(sum(weights))
        out = []
        for _ in range(k):
            r, acc = self.random() * total, 0.0
            pick = population[-1]
            for item, w in zip(population, weights):
                acc += w
                if r < acc:
                    pick = item
                    break
            out.append(pick)
        return out
    def shuffle(self, x):
        for i in range(len(x) - 1, 0, -1):
            j = self._next() % (i + 1)
            x[i], x[j] = x[j], x[i]
    def sample(self, population, k):
        pool = list(population)
        if k > len(pool):
            raise ValueError("sample larger than population")
        self.shuffle(pool)
        return pool[:k]
    def gauss(self, mu=0.0, sigma=1.0):
        u = 1.0 - self.random()
        return mu + sigma * _math.sqrt(-2.0 * _math.log(u)) * _math.cos(_math.tau * self.random())
    normalvariate = gauss

_inst = Random()
seed = _inst.seed
random = _inst.random
uniform = _inst.uniform
randrange = _inst.randrange
randint = _inst.randint
choice = _inst.choice
choices = _inst.choices
shuffle = _inst.shuffle
sample = _inst.sample
gauss = _inst.gauss
normalvariate = _inst.gauss
'''.replace("_hd_entropy", repr(_hd_entropy)))
