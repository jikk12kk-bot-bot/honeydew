"""Converts Spleeter's 4stems checkpoint (Deezer, MIT License) into Honeydew's stem model, `.hdst`
(crates/audio/src/stems.rs has the format): f16 kernels, each batch norm folded into a scale and a shift.

    python tools/stems/convert.py pretrained_models/4stems honeydew-stems-4.hdst
"""

import struct
import sys

import numpy as np
import tensorflow as tf

STEMS = ["vocals", "drums", "bass", "other"]
FILTERS = [16, 32, 64, 128, 256, 512]
UPS = [(512, 256), (512, 128), (256, 64), (128, 32), (64, 16), (32, 1)]
# `.hdst`'s number for ELU (LeakyReLU 0, ReLU 1).
ELU = 2
# Keras' BatchNormalization default.
EPSILON = 1e-3


def main(src, dst):
    reader = tf.train.load_checkpoint(src)
    names = sorted(reader.get_variable_to_shape_map())
    print("\n".join(n for n in names if "Adam" not in n))

    def get(name):
        if name in names:
            return reader.get_tensor(name)
        found = [n for n in names if n.endswith("/" + name)]
        assert len(found) == 1, (name, found)
        return reader.get_tensor(found[0])

    def layer(base, i):
        return base if i == 0 else f"{base}_{i}"

    out = open(dst, "wb")
    out.write(b"HDST")
    out.write(struct.pack("<II", 1, len(STEMS)))
    for stem in STEMS:
        b = stem.encode()
        out.write(struct.pack("<B", len(b)) + b)
    # The activations, down and up: 4stems.json's conv_activation and deconv_activation, ELU (2) both.
    out.write(struct.pack("<BB", ELU, ELU))

    def tensor(arr, kind):
        arr = np.ascontiguousarray(np.asarray(arr).astype("<f2" if kind == 1 else "<f4"))
        out.write(struct.pack("<BB", kind, arr.ndim))
        out.write(struct.pack("<" + "I" * arr.ndim, *arr.shape))
        out.write(arr.tobytes())

    def norm(i):
        name = layer("batch_normalization", i)
        gamma, beta = get(name + "/gamma"), get(name + "/beta")
        mean, var = get(name + "/moving_mean"), get(name + "/moving_variance")
        scale = gamma / np.sqrt(var + EPSILON)
        tensor(scale, 2)
        tensor(beta - mean * scale, 2)

    for u in range(len(STEMS)):
        cin = 2
        for k, cout in enumerate(FILTERS):
            name = layer("conv2d", 7 * u + k)
            w = get(name + "/kernel")
            assert w.shape == (5, 5, cin, cout), (name, w.shape)
            tensor(w, 1)
            tensor(get(name + "/bias"), 2)
            norm(12 * u + k)
            cin = cout
        for k, (cin, cout) in enumerate(UPS):
            name = layer("conv2d_transpose", 6 * u + k)
            w = get(name + "/kernel")
            # TensorFlow keeps a transposed kernel as [ky][kx][out][in].
            assert w.shape == (5, 5, cout, cin), (name, w.shape)
            tensor(w.transpose(0, 1, 3, 2), 1)
            tensor(get(name + "/bias"), 2)
            norm(12 * u + 6 + k)
        name = layer("conv2d", 7 * u + 6)
        w = get(name + "/kernel")
        assert w.shape == (4, 4, 1, 2), (name, w.shape)
        tensor(w, 1)
        tensor(get(name + "/bias"), 2)
    out.close()


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
