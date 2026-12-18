"""Prepare the East Dock crate's 18 external maps for instance_passes."""

import io
import json
import struct
import sys
from pathlib import Path

import ispc_texcomp as codec
import numpy as np
from PIL import Image


def encode(image, srgb):
    settings = codec.BC7EncSettings.from_profile("alpha_slow")
    pixels = np.asarray(image.convert("RGBA"))
    size = image.width
    assert image.height == size and size == 128
    levels = []
    while True:
        n = len(pixels)
        padded = np.pad(
            pixels, ((0, max(0, 4 - n)), (0, max(0, 4 - n)), (0, 0)), "edge"
        )
        surface = codec.RGBASurface(padded.tobytes(), len(padded), len(padded))
        levels.append(codec.compress_blocks_bc7(surface, settings))
        if n == 1:
            break
        # Match the renderer's linear box filter and gamma for color maps.
        gamma = np.array([2.2, 2.2, 2.2, 1]) if srgb else 1
        linear = (pixels / 255.0) ** gamma
        smaller = linear.reshape(n // 2, 2, n // 2, 2, 4).mean(axis=(1, 3))
        pixels = (smaller ** (1 / gamma) * 255 + 0.5).astype(np.uint8)

    # KTX2 basic descriptor with one 128-bit BC7 sample per 4x4 block.
    dfd = struct.pack(
        "<IIHH4B4B8B4BIII",
        44,
        0,
        2,
        40,
        134,
        1,
        2 if srgb else 1,
        0,
        3,
        3,
        0,
        0,
        16,
        *([0] * 7),
        0,
        0,
        127,
        0,
        0,
        0,
        0xFFFFFFFF,
    )
    offset = 80 + 24 * len(levels)
    header = b"\xabKTX 20\xbb\r\n\x1a\n" + struct.pack(
        "<13I2Q",
        146 if srgb else 145,
        1,
        size,
        size,
        0,
        0,
        1,
        len(levels),
        0,
        offset,
        len(dfd),
        0,
        0,
        0,
        0,
    )
    offset += len(dfd)
    padding = bytes(-offset % 16)
    offset += len(padding)
    index = []
    for data in reversed(levels):
        index.append(struct.pack("<QQQ", offset, len(data), len(data)))
        offset += len(data)
    return (
        header + b"".join(reversed(index)) + dfd + padding + b"".join(reversed(levels))
    )


def main(out):
    out.mkdir(parents=True, exist_ok=True)
    glb = Path("examples/fps-3d/assets/case.glb").read_bytes()
    length = struct.unpack_from("<I", glb, 12)[0]
    scene = json.loads(glb[20 : 20 + length])
    binary = glb[28 + length :]
    for i, entry in enumerate(scene["images"]):
        view = scene["bufferViews"][entry["bufferView"]]
        start = view.get("byteOffset", 0)
        raw = binary[start : start + view["byteLength"]]
        (out / f"{i}.png").write_bytes(raw)
        image = Image.open(io.BytesIO(raw))
        (out / f"{i}.ktx2").write_bytes(encode(image, i % 3 == 0))


if __name__ == "__main__":
    main(Path(sys.argv[1]))
