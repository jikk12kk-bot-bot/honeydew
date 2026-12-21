"""Converts SCNet's MUSDB18-HQ checkpoint (starrytong/SCNet, MIT License) into Honeydew's stem model, `.hdst` v2
(crates/audio/src/stems.rs has the format): every tensor of the state dict under its PyTorch name, the large ones as
f16, the rest (biases, norms) as f32.

    python tools/stems/convert.py checkpoint.th assets/models/stems-scnet.hdst
"""

import os
import struct
import sys

import numpy as np
import torch

STEMS = ["drums", "bass", "other", "vocals"]
# Tensors of more values than this are kept as f16.
HALF_FROM = 4096


def main(src, dst):
    checkpoint = torch.load(src, map_location="cpu", weights_only=False)
    state = checkpoint["best_state"] if "best_state" in checkpoint else checkpoint
    state = {(k[7:] if k.startswith("module.") else k): v for k, v in state.items()}
    tensors = {k: v.detach().float().numpy() for k, v in state.items() if torch.is_tensor(v) and v.is_floating_point()}
    skipped = sorted(set(state) - set(tensors))
    if skipped:
        print("skipped (not float tensors):", skipped)

    out = open(dst, "wb")
    out.write(b"HDST")
    out.write(struct.pack("<II", 2, len(STEMS)))
    for stem in STEMS:
        b = stem.encode()
        out.write(struct.pack("<B", len(b)) + b)
    out.write(struct.pack("<I", len(tensors)))
    params = halves = 0
    worst = 0.0
    for name, arr in tensors.items():
        b = name.encode()
        out.write(struct.pack("<H", len(b)) + b)
        kind = 1 if arr.size > HALF_FROM else 2
        data = np.ascontiguousarray(arr.astype("<f2" if kind == 1 else "<f4"))
        if kind == 1:
            halves += arr.size
            peak = float(np.abs(arr).max()) or 1.0
            worst = max(worst, float(np.abs(data.astype(np.float32) - arr).max()) / peak)
            assert np.isfinite(data).all(), name
        out.write(struct.pack("<BB", kind, arr.ndim))
        out.write(struct.pack("<" + "I" * arr.ndim, *arr.shape))
        out.write(data.tobytes())
        params += arr.size
        print(f"{name} {list(arr.shape)} {'f16' if kind == 1 else 'f32'}")
    out.close()
    size = os.path.getsize(dst)
    print(f"{len(tensors)} tensors, {params:,} parameters ({halves:,} as f16, worst relative rounding {worst:.2e}),"
          f" {size:,} bytes")


if __name__ == "__main__":
    main(*sys.argv[1:])
