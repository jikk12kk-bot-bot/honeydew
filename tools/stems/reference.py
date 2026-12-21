"""SCNet's own stems of a clip, the reference the stem model is checked against (.github/workflows/stems-model.yml):
SCNet's inference (the mix normalized by its mono mean and deviation, `apply_model`, scaled back) with no random
shifts, and the segment and overlap Honeydew uses (crates/audio/src/stems.rs).

    python tools/stems/reference.py SCNet checkpoint.th clip.wav ref
"""

import os
import sys

import numpy as np
import soundfile as sf
import torch
import yaml

SEGMENT = 20
OVERLAP = 0.25


def main(repo, checkpoint, clip, out):
    sys.path.insert(0, repo)
    from scnet.SCNet import SCNet
    from scnet.apply import apply_model

    with open(os.path.join(repo, "conf", "config.yaml")) as f:
        config = yaml.safe_load(f)
    model = SCNet(**config["model"])
    state = torch.load(checkpoint, map_location="cpu", weights_only=False)["best_state"]
    model.load_state_dict({(k[7:] if k.startswith("module.") else k): v for k, v in state.items()})
    model.eval()
    print(f"SCNet: {sum(p.numel() for p in model.parameters()):,} parameters, sources {model.sources}")

    data, rate = sf.read(clip, dtype="float32", always_2d=True)
    assert rate == 44100, rate
    mix = torch.from_numpy(np.ascontiguousarray(data.T))
    if mix.shape[0] == 1:
        mix = mix.repeat(2, 1)
    mono = mix.mean(0)
    mean, std = mono.mean(), mono.std()
    with torch.no_grad():
        estimates = apply_model(model, ((mix - mean) / std)[None], shifts=0, segment=SEGMENT, overlap=OVERLAP)[0]
    estimates = estimates * std + mean
    os.makedirs(out, exist_ok=True)
    for name, stem in zip(model.sources, estimates):
        sf.write(os.path.join(out, f"{name}.wav"), stem.numpy().T, rate, subtype="FLOAT")
        print(f"{name}: rms {float(stem.pow(2).mean().sqrt()):.4f}")


if __name__ == "__main__":
    main(*sys.argv[1:])
