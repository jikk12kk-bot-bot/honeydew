# Honeydew's script epilogue (src/script/mod.rs): after the script, `notes` as one line per note for the app to read,
# in `_hd_out`, or what is wrong with it in `_hd_err`. Each line: key start length velocity pan slide.

def _hd_collect():
    try:
        items = list(notes)
    except Exception:
        return None, "`notes` must be a list of notes, not " + type(notes).__name__
    lines = []
    for i, n in enumerate(items):
        where = "notes[%d]" % i
        if isinstance(n, Note):
            fields = (n.key, n.start, n.length, n.velocity, n.pan, n.slide)
        elif isinstance(n, (tuple, list)) and 2 <= len(n) <= 6:
            fields = tuple(n) + (1.0, 0.8, 0.0, False)[len(n) - 2:]
        else:
            return None, where + ": a note must be a Note or a tuple (key, start[, length, velocity, pan, slide]), not " + repr(n)
        try:
            key = int(round(float(fields[0])))
            start, length, velocity, pan = (float(x) for x in fields[1:5])
        except Exception:
            return None, where + ": key, start, length, velocity and pan must be numbers: " + repr(n)
        if not 0 <= key <= 127:
            return None, where + ": key %d is outside 0-127" % key
        for name, value in (("start", start), ("length", length), ("velocity", velocity), ("pan", pan)):
            if value != value or value in (float("inf"), float("-inf")):
                return None, where + ": " + name + " is not a number"
        lines.append("%d %r %r %r %r %d" % (key, start, length, velocity, pan, 1 if fields[5] else 0))
    return "\n".join(lines), None


try:
    _hd_out, _hd_err = _hd_collect()
except NameError:
    _hd_out, _hd_err = None, "the script removed `notes`"
if _hd_out is None:
    _hd_out = ""
if _hd_err is None:
    _hd_err = ""
_hd_log_out = "".join(_hd_log)
