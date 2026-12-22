#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright (C) 2026 MOSSLS
"""Verification harness for effectcraft-helper-mos-warpchroma (mos.warpchroma)."""

import json
import math
import os
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

MAGIC = "@ec-helper "
EFFECT_ID = "mos.warpchroma"
CLI_BIN = Path("/run/media/koggua/43B58C294509EAD9/ruanjian/EffectCraft/effectcraft-cli")
REPO_ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = REPO_ROOT / "tests" / "out"

# Flat parameter indices (17 f64 values)
I_CENTER_X = 0
I_CENTER_Y = 1
I_STEPS = 2
I_CURVE = 3
I_FROM_Z = 4
I_FROM_ROTATE = 5
I_FROM_SHIFT_X = 6
I_FROM_SHIFT_Y = 7
I_TO_Z = 8
I_TO_ROTATE = 9
I_TO_SHIFT_X = 10
I_TO_SHIFT_Y = 11
I_RADIAL_WARP = 12
I_COLOR_BOOST = 13
I_WRAP_MODE = 14
I_PRESERVE_ALPHA = 15
I_MIX = 16


def write_png(path: Path, width: int, height: int, rgba_f32: list[float]) -> None:
    """Write a premultiplied float RGBA buffer as an 8-bit sRGB-ish RGBA PNG (stdlib only)."""
    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter type None
        row_off = y * width * 4
        for x in range(width):
            i = row_off + x * 4
            r, g, b, a = rgba_f32[i], rgba_f32[i + 1], rgba_f32[i + 2], rgba_f32[i + 3]
            a_c = max(0.0, min(1.0, a))
            if a_c > 1e-6:
                ur = max(0.0, min(1.0, r / a_c))
                ug = max(0.0, min(1.0, g / a_c))
                ub = max(0.0, min(1.0, b / a_c))
            else:
                ur = ug = ub = 0.0
            raw.extend((
                int(round(ur * 255.0)),
                int(round(ug * 255.0)),
                int(round(ub * 255.0)),
                int(round(a_c * 255.0)),
            ))

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw), 6)) + chunk(b"IEND", b"")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(png)


def make_test_scene(w: int, h: int, transparent_bg: bool = False) -> list[float]:
    """High-contrast geometric pattern with crisp rings, grid, and bars."""
    buf = [0.0] * (w * h * 4)
    cx, cy = w * 0.5, h * 0.5
    min_dim = min(w, h)
    for y in range(h):
        for x in range(w):
            dx = (x + 0.5) - cx
            dy = (y + 0.5) - cy
            r = math.hypot(dx, dy)
            on_white = False
            # Concentric crisp rings
            for radius, thick in [(0.12, 0.022), (0.24, 0.018), (0.36, 0.015), (0.45, 0.012)]:
                if abs(r / min_dim - radius) < thick * 0.5:
                    on_white = True
            # Crosshair ticks & square frame
            if abs(dx) < min_dim * 0.008 and r < min_dim * 0.48:
                on_white = True
            if abs(dy) < min_dim * 0.008 and r < min_dim * 0.48:
                on_white = True
            # Grid dots in outer corners
            if abs(dx) > min_dim * 0.25 and abs(dy) > min_dim * 0.18:
                gx = x % 24
                gy = y % 24
                if gx < 3 or gy < 3:
                    on_white = True
            off = (y * w + x) * 4
            if on_white:
                buf[off:off + 4] = [1.0, 1.0, 1.0, 1.0]
            elif transparent_bg:
                buf[off:off + 4] = [0.0, 0.0, 0.0, 0.0]
            else:
                buf[off:off + 4] = [0.05, 0.05, 0.06, 1.0]
    return buf


def make_default_flat(w: int, h: int, origin: tuple[float, float] = (0.0, 0.0)) -> list[float]:
    return [
        origin[0] + w * 0.5,
        origin[1] + h * 0.5,
        12.0,   # steps
        0.0,    # curve
        1.04,   # from_z
        0.0,    # from_rotate
        0.0,    # from_shift_x
        0.0,    # from_shift_y
        0.96,   # to_z
        0.0,    # to_rotate
        0.0,    # to_shift_x
        0.0,    # to_shift_y
        0.0,    # radial_warp
        0.0,    # color_boost
        0.0,    # wrap_mode = Mirror
        1.0,    # preserve_alpha = true
        100.0,  # mix = 100%
    ]


class HelperClient:
    def __init__(self, binary: Path, lang: str = "zh"):
        env = os.environ.copy()
        env["MOS_LANG"] = lang
        env.pop("MOS_NAMES_LANG", None)
        env.pop("MOS_PARAMS_LANG", None)
        self.tmp_dir = tempfile.TemporaryDirectory(prefix="mos_warpchroma_")
        self.frames_path = Path(self.tmp_dir.name) / "frames.bin"
        self.frames_path.write_bytes(b"")
        self.proc = subprocess.Popen(
            [str(binary), "--effectcraft-helper"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )

    def send(self, obj: dict) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(obj) + "\n")
        self.proc.stdin.flush()

    def recv(self) -> dict:
        assert self.proc.stdout is not None
        while True:
            line = self.proc.stdout.readline()
            if not line:
                err = self.proc.stderr.read() if self.proc.stderr else ""
                raise RuntimeError(f"helper closed stdout unexpectedly. stderr={err}")
            if line.startswith(MAGIC):
                return json.loads(line[len(MAGIC):])

    def hello(self) -> dict:
        self.send({"op": "hello", "version": 1, "frames": str(self.frames_path)})
        reply = self.recv()
        assert reply["op"] == "hello", reply
        assert reply["version"] == 1, reply
        return reply

    def describe(self) -> dict:
        self.send({"op": "describe"})
        reply = self.recv()
        assert reply["op"] == "effects", reply
        assert reply["errors"] == [], reply
        return reply

    def ping(self) -> None:
        self.send({"op": "ping"})
        reply = self.recv()
        assert reply == {"op": "pong"}, reply

    def render(
        self,
        pixels: list[float],
        width: int,
        height: int,
        flat: list[float],
        origin: tuple[float, float] = (0.0, 0.0),
        scale: float = 1.0,
        layer_size: tuple[float, float] | None = None,
    ) -> tuple[list[float], float]:
        if layer_size is None:
            layer_size = (width / scale, height / scale)
        raw = struct.pack(f"<{len(pixels)}f", *pixels)
        self.frames_path.write_bytes(raw)
        t0 = time.perf_counter()
        self.send({
            "op": "render",
            "effect": EFFECT_ID,
            "instance": 1,
            "time": 0.0,
            "frame": {
                "offset": 0,
                "width": width,
                "height": height,
                "origin": [origin[0], origin[1]],
                "scale": scale,
            },
            "layer_size": [layer_size[0], layer_size[1]],
            "flat": flat,
            "texts": [],
            "frame_rate": 30.0,
            "frame_range": [0.0, 5.0],
        })
        reply = self.recv()
        elapsed_ms = (time.perf_counter() - t0) * 1000.0
        assert reply == {"op": "done"}, reply
        out_raw = self.frames_path.read_bytes()
        assert len(out_raw) == len(raw)
        out = list(struct.unpack(f"<{len(pixels)}f", out_raw))
        return out, elapsed_ms

    def close(self) -> None:
        try:
            self.send({"op": "shutdown"})
            self.proc.wait(timeout=5)
        except Exception:
            self.proc.kill()
        finally:
            self.tmp_dir.cleanup()


def assert_finite(buf: list[float], label: str) -> None:
    for i, v in enumerate(buf):
        if not math.isfinite(v):
            raise AssertionError(f"{label}: non-finite float {v} at index {i}")


def max_chroma_diff(buf: list[float]) -> float:
    m = 0.0
    for i in range(0, len(buf), 4):
        d = abs(buf[i] - buf[i + 2])
        if d > m:
            m = d
    return m


def validate_manifests(binary: Path) -> None:
    manifests = {}
    for lang, expected_cat, expected_name in [
        ("zh", "MOS 形变", "mos_色散扭曲"),
        ("en", "MOS Deform", "mos_warpchroma"),
    ]:
        h = HelperClient(binary, lang=lang)
        try:
            hello = h.hello()
            assert hello["name"] == expected_name, f"{lang}: hello name={hello['name']}"
            assert hello["loads"] == [], hello
            desc = h.describe()
            assert len(desc["effects"]) == 1, desc
            entry = desc["effects"][0]
            assert entry["padding"] is False, f"expected padding=false, got {entry['padding']}"
            m = entry["manifest"]
            assert m["api"] == 2
            assert m["id"] == EFFECT_ID
            assert m["category"] == expected_cat, m["category"]
            assert m["name"] == expected_name, m["name"]
            assert m["description"], "empty description"
            h.ping()

            # Check slider/popup validity and flat count
            flat_slots = 0
            for p in m["params"]:
                assert p["id"] and p["name"], p
                t = p["type"]
                if t == "slider":
                    assert p["min"] <= p["default"] <= p["max"], p
                    if "sliderMin" in p and "sliderMax" in p:
                        assert p["sliderMin"] <= p["sliderMax"], p
                    flat_slots += 1
                elif t == "popup":
                    opts = p["options"]
                    assert isinstance(opts, list) and len(opts) >= 2, p
                    assert isinstance(p["default"], int) and 0 <= p["default"] < len(opts), p
                    flat_slots += 1
                elif t in ("angle", "checkbox", "layer"):
                    flat_slots += 1
                elif t == "point":
                    flat_slots += 2
                elif t == "point3":
                    flat_slots += 3
                elif t == "color":
                    flat_slots += 4
                elif t in ("text", "hidden"):
                    pass
                else:
                    raise AssertionError(f"unexpected param type: {t}")
            assert flat_slots == 17, f"expected 17 flat slots, got {flat_slots}"
            manifests[lang] = m
        finally:
            h.close()

    # Cross-check zh and en parity
    pz = manifests["zh"]["params"]
    pe = manifests["en"]["params"]
    assert len(pz) == len(pe), "zh/en param count mismatch"
    for a, b in zip(pz, pe):
        assert a["id"] == b["id"] and a["type"] == b["type"]
        if a["type"] == "popup":
            assert len(a["options"]) == len(b["options"]), f"popup length mismatch for {a['id']}"
        if "group" in a or "group" in b:
            assert a.get("group") and b.get("group"), f"group mismatch for {a['id']}"
    print(f"[PASS] manifest & i18n checks (zh/en, {len(pz)} params, 17 flat slots, padding=false)")


def validate_renders(binary: Path) -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    w, h_px = 384, 256
    scene = make_test_scene(w, h_px, transparent_bg=False)
    scene_alpha = make_test_scene(w, h_px, transparent_bg=True)
    write_png(OUT_DIR / "input.png", w, h_px, scene)

    client = HelperClient(binary, lang="en")
    try:
        client.hello()
        client.ping()

        # 1) Mix = 0 bit-exact identity (compare f32-rounded input to output bytes)
        scene_f32 = list(struct.unpack(f"<{len(scene)}f", struct.pack(f"<{len(scene)}f", *scene)))
        f_mix0 = make_default_flat(w, h_px)
        f_mix0[I_MIX] = 0.0
        f_mix0[I_FROM_Z] = 1.25
        f_mix0[I_TO_Z] = 0.75
        out_mix0, _ = client.render(scene_f32, w, h_px, f_mix0)
        assert out_mix0 == scene_f32, "mix=0 must be bit-exact identity"
        print("[PASS] mix=0 bit-exact identity")

        # 2) From == To identity
        f_id = make_default_flat(w, h_px)
        f_id[I_FROM_Z] = 1.0
        f_id[I_TO_Z] = 1.0
        out_id, _ = client.render(scene, w, h_px, f_id)
        assert_finite(out_id, "identity")
        max_id_err = max(abs(a - b) for a, b in zip(out_id, scene))
        assert max_id_err < 1e-5, f"From==To max err={max_id_err}"
        print(f"[PASS] From==To identity (max_err={max_id_err:.2e})")

        # 3) Flat white neutrality under strong warp
        fw, fh = 96, 64
        white = [1.0, 1.0, 1.0, 1.0] * (fw * fh)
        f_w = make_default_flat(fw, fh)
        f_w[I_FROM_Z] = 1.3
        f_w[I_TO_Z] = 0.7
        f_w[I_FROM_ROTATE] = 12.0
        f_w[I_TO_ROTATE] = -12.0
        f_w[I_FROM_SHIFT_X] = 14.0
        f_w[I_TO_SHIFT_X] = -14.0
        f_w[I_RADIAL_WARP] = 0.3
        f_w[I_COLOR_BOOST] = 100.0
        out_w, _ = client.render(white, fw, fh, f_w)
        assert_finite(out_w, "white")
        max_w_err = max(abs(v - 1.0) for v in out_w)
        assert max_w_err < 1e-4, f"flat white drift={max_w_err}"
        print(f"[PASS] flat white neutrality under strong warp (max_err={max_w_err:.2e})")

        # 4) Default zoom dispersion
        f_def = make_default_flat(w, h_px)
        out_def, ms_def = client.render(scene, w, h_px, f_def)
        assert_finite(out_def, "default")
        c_def = max_chroma_diff(out_def)
        assert c_def > 0.4, f"default zoom chroma too weak: {c_def}"
        write_png(OUT_DIR / "default_zoom.png", w, h_px, out_def)
        print(f"[PASS] default zoom dispersion (max |R-B|={c_def:.3f}, {ms_def:.1f} ms)")

        # 5) Shift + rotate + curve
        f_sr = make_default_flat(w, h_px)
        f_sr[I_STEPS] = 20.0
        f_sr[I_CURVE] = 0.35
        f_sr[I_FROM_Z] = 1.02
        f_sr[I_TO_Z] = 0.98
        f_sr[I_FROM_ROTATE] = 4.0
        f_sr[I_TO_ROTATE] = -4.0
        f_sr[I_FROM_SHIFT_X] = 16.0
        f_sr[I_TO_SHIFT_X] = -16.0
        out_sr, ms_sr = client.render(scene, w, h_px, f_sr)
        assert_finite(out_sr, "shift_rotate")
        c_sr = max_chroma_diff(out_sr)
        assert c_sr > 0.4, c_sr
        write_png(OUT_DIR / "shift_rotate.png", w, h_px, out_sr)
        print(f"[PASS] shift + rotate + curve (max |R-B|={c_sr:.3f}, {ms_sr:.1f} ms)")

        # 6) Radial lens warp
        f_rad = make_default_flat(w, h_px)
        f_rad[I_FROM_Z] = 1.0
        f_rad[I_TO_Z] = 1.0
        f_rad[I_RADIAL_WARP] = 0.25
        out_rad, _ = client.render(scene, w, h_px, f_rad)
        assert_finite(out_rad, "radial")
        c_rad = max_chroma_diff(out_rad)
        assert c_rad > 0.3, c_rad
        write_png(OUT_DIR / "radial_warp.png", w, h_px, out_rad)
        print(f"[PASS] radial lens warp (max |R-B|={c_rad:.3f})")

        # 7) Color boost prism
        f_boost = make_default_flat(w, h_px)
        f_boost[I_FROM_Z] = 1.08
        f_boost[I_TO_Z] = 0.92
        f_boost[I_COLOR_BOOST] = 100.0
        out_boost, _ = client.render(scene, w, h_px, f_boost)
        assert_finite(out_boost, "boost")
        write_png(OUT_DIR / "boost_prism.png", w, h_px, out_boost)
        print(f"[PASS] color boost prism (max |R-B|={max_chroma_diff(out_boost):.3f})")

        # 8) Transparent cutout with preserve_alpha = true vs false
        f_pa_on = make_default_flat(w, h_px)
        f_pa_on[I_FROM_Z] = 1.1
        f_pa_on[I_TO_Z] = 0.9
        f_pa_on[I_PRESERVE_ALPHA] = 1.0
        out_pa_on, _ = client.render(scene_alpha, w, h_px, f_pa_on)
        assert_finite(out_pa_on, "preserve_alpha_on")
        for i in range(0, len(scene_alpha), 4):
            assert abs(out_pa_on[i + 3] - scene_alpha[i + 3]) < 1e-6
            if scene_alpha[i + 3] == 0.0:
                assert out_pa_on[i:i + 4] == [0.0, 0.0, 0.0, 0.0]

        f_pa_off = list(f_pa_on)
        f_pa_off[I_PRESERVE_ALPHA] = 0.0
        out_pa_off, _ = client.render(scene_alpha, w, h_px, f_pa_off)
        assert_finite(out_pa_off, "preserve_alpha_off")
        spilled = sum(
            1 for i in range(0, len(scene_alpha), 4)
            if scene_alpha[i + 3] == 0.0 and out_pa_off[i + 3] > 0.01
        )
        assert spilled > 1000, f"expected transparent halo spill, got {spilled} px"
        write_png(OUT_DIR / "alpha_halo.png", w, h_px, out_pa_off)
        print(f"[PASS] preserve_alpha true/false (halo spilled={spilled} px)")

        # 9) Wrap modes (Mirror / Clamp / Repeat / Transparent)
        wrap_corners = []
        for mode in (0, 1, 2, 3):
            f_m = make_default_flat(fw, fh)
            f_m[I_FROM_Z] = 1.0
            f_m[I_TO_Z] = 1.0
            f_m[I_FROM_SHIFT_X] = -18.0
            f_m[I_TO_SHIFT_X] = -18.0
            f_m[I_WRAP_MODE] = float(mode)
            f_m[I_PRESERVE_ALPHA] = 0.0
            grad = []
            for _y in range(fh):
                for x in range(fw):
                    u = x / (fw - 1)
                    grad.extend([1.0 - u, 0.15, u, 1.0])
            out_m, _ = client.render(grad, fw, fh, f_m)
            assert_finite(out_m, f"wrap_{mode}")
            wrap_corners.append(tuple(round(v, 3) for v in out_m[:4]))
        assert len(set(wrap_corners)) == 4, f"wrap modes should differ: {wrap_corners}"
        assert wrap_corners[3] == (0.0, 0.0, 0.0, 0.0), wrap_corners[3]
        print(f"[PASS] wrap modes distinct: {wrap_corners}")

        # 10) Half-scale + shifted origin check
        f_sc = make_default_flat(192, 128, origin=(10.0, 6.0))
        f_sc[I_FROM_SHIFT_X] = 20.0
        f_sc[I_TO_SHIFT_X] = -20.0
        half_scene = make_test_scene(192, 128, transparent_bg=False)
        out_sc, _ = client.render(half_scene, 192, 128, f_sc, origin=(10.0, 6.0), scale=0.5, layer_size=(384.0, 256.0))
        assert_finite(out_sc, "half_scale")
        assert max_chroma_diff(out_sc) > 0.3
        print("[PASS] half-scale + shifted origin render")

        # 11) 1080p performance timing (12 steps default)
        pw, ph = 1920, 1080
        big = [0.5, 0.5, 0.5, 1.0] * (pw * ph)
        f_big = make_default_flat(pw, ph)
        _, ms_1080 = client.render(big, pw, ph, f_big)
        print(f"[INFO] 1920x1080 render (12 steps, Mirror, IPC included): {ms_1080:.1f} ms")
    finally:
        client.close()


def validate_effectcraft_e2e(binary: Path) -> None:
    if not CLI_BIN.is_file():
        raise AssertionError(f"effectcraft-cli not found at {CLI_BIN}")
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    out_png = OUT_DIR / "e2e_effectcraft.png"
    if out_png.exists():
        out_png.unlink()

    env = os.environ.copy()
    env["EFFECTCRAFT_HELPERS"] = "1"
    env["EFFECTCRAFT_HELPER_PATH"] = str(binary.resolve())
    env["MOS_LANG"] = "en"

    commands = [
        {"command": "comp.new", "params": {"name": "WarpChromaE2E", "width": 640, "height": 360, "frameRate": 30, "duration": 2.0, "background": [0.04, 0.04, 0.06]}},
        {"command": "layer.newShape", "params": {"kind": "ellipse", "name": "Ring", "size": [220, 220], "fill": None, "stroke": "#ffffff", "strokeWidth": 18, "position": [320, 180]}},
        {"command": "effect.helpers.list", "params": {}},
        {"command": "effect.apply", "params": {"effect": EFFECT_ID}},
        {"command": "comp.saveFrameAs", "params": {"path": str(out_png), "time": 0.0, "transparent": False}},
    ]
    payload = "\n".join(json.dumps(c) for c in commands) + "\n"
    proc = subprocess.run(
        [str(CLI_BIN), "--empty", "run", "--commands", "-"],
        input=payload,
        text=True,
        capture_output=True,
        env=env,
        timeout=60,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"effectcraft-cli failed (rc={proc.returncode})\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    if not out_png.is_file() or out_png.stat().st_size < 1000:
        raise AssertionError(
            f"E2E PNG missing or too small: {out_png}\nstdout:\n{proc.stdout}\nstderr:\n{proc.stderr}"
        )
    header = out_png.read_bytes()[:8]
    assert header == b"\x89PNG\r\n\x1a\n", f"invalid PNG header: {header!r}"
    # Decode IDAT minimally to verify chromatic R != B separation in EffectCraft output!
    data = out_png.read_bytes()
    pos = 8
    idat = bytearray()
    w = h = 0
    color_type = 0
    while pos < len(data):
        length = struct.unpack(">I", data[pos:pos + 4])[0]
        ctype = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            w, h, _, color_type = struct.unpack(">IIBB", body[:10])
        elif ctype == b"IDAT":
            idat.extend(body)
        elif ctype == b"IEND":
            break
    bpp = 4 if color_type == 6 else 3
    raw = zlib.decompress(bytes(idat))
    stride = 1 + w * bpp
    # Reconstruct scanlines (handle filter types 0..4)
    prev = bytearray(w * bpp)
    max_rb = 0
    for y in range(h):
        ftype = raw[y * stride]
        row = bytearray(raw[y * stride + 1:(y + 1) * stride])
        if ftype == 1:
            for i in range(bpp, len(row)):
                row[i] = (row[i] + row[i - bpp]) & 0xFF
        elif ftype == 2:
            for i in range(len(row)):
                row[i] = (row[i] + prev[i]) & 0xFF
        elif ftype == 3:
            for i in range(len(row)):
                a = row[i - bpp] if i >= bpp else 0
                row[i] = (row[i] + ((a + prev[i]) >> 1)) & 0xFF
        elif ftype == 4:
            for i in range(len(row)):
                a = row[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                row[i] = (row[i] + pr) & 0xFF
        prev = row
        for x in range(w):
            d = abs(row[x * bpp] - row[x * bpp + 2])
            if d > max_rb:
                max_rb = d
    assert max_rb > 40, f"E2E PNG shows insufficient chromatic separation (max |R-B|={max_rb})"
    print(f"[PASS] effectcraft-cli E2E render ({w}x{h}, {out_png.stat().st_size} bytes, max |R-B|={max_rb})")


def main() -> int:
    if len(sys.argv) < 2:
        print(f"usage: {sys.argv[0]} <path-to-helper-binary>", file=sys.stderr)
        return 2
    binary = Path(sys.argv[1]).resolve()
    if not binary.is_file():
        print(f"helper binary not found: {binary}", file=sys.stderr)
        return 2
    validate_manifests(binary)
    validate_renders(binary)
    validate_effectcraft_e2e(binary)
    print(f"[ALL PASS] sample PNGs written to {OUT_DIR}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
