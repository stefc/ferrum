"""Exportiert ein Stufe-A-JSON-Preset als Rust-const-Bloecke fuer audio_dt.rs."""

from __future__ import annotations

import argparse
import sys

from dsp_model import StageAPreset
from rbj import is_stable


def _fmt_f32(x: float) -> str:
    s = f"{x:.9f}".rstrip("0")
    if s.endswith("."):
        s += "0"
    return s


def emit_rust(preset: StageAPreset) -> str:
    for m, stages in enumerate(preset.cab):
        for j, c in enumerate(stages):
            if not is_stable(c):
                raise ValueError(f"Instabiles Biquad erkannt in CAB[{m}][{j}]: {c}")

    lines: list[str] = []
    lines.append("// Automatisch generiert von tools/audio-ddsp/codegen_rust.py (Stufe A)")
    lines.append("const CAB: [[[f32; 5]; 6]; 3] = [")
    for stages in preset.cab:
        lines.append("    [")
        for c in stages:
            vals = ", ".join(f"{v:.9f}" for v in c)
            lines.append(f"        [{vals}],")
        lines.append("    ],")
    lines.append("];")
    lines.append("")
    lines.append("const GUITAR_LANES: [GuitarLanePreset; 3] = [")
    for g in preset.guitar_lanes:
        lines.append("    GuitarLanePreset {")
        lines.append(f"        spread: {g.spread},")
        lines.append(f"        vibrato_speed: {_fmt_f32(g.vibrato_speed)},")
        lines.append(f"        depth: {_fmt_f32(g.depth)},")
        lines.append(f"        drive: {_fmt_f32(g.drive)},")
        lines.append(f"        level: {_fmt_f32(g.level)},")
        lines.append("    },")
    lines.append("];")
    lines.append("")
    lines.append("const GUITAR_TONE: GuitarTonePreset = GuitarTonePreset {")
    for k, v in preset.guitar_tone.__dict__.items():
        lines.append(f"    {k}: {_fmt_f32(v)},")
    lines.append("};")
    lines.append("")
    lines.append("const BASS_TONE: BassTonePreset = BassTonePreset {")
    for k, v in preset.bass_tone.__dict__.items():
        lines.append(f"    {k}: {_fmt_f32(v)},")
    lines.append("};")
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="Stufe-A-Preset nach Rust-const exportieren.")
    parser.add_argument("input_json", help="Pfad zum optimierten Stage-A-JSON.")
    parser.add_argument("-o", "--output", help="Ausgabedatei (.rs); ohne Angabe stdout.")
    args = parser.parse_args()

    preset = StageAPreset.load_json(args.input_json)
    code = emit_rust(preset)
    if args.output:
        with open(args.output, "w", encoding="utf-8") as fh:
            fh.write(code)
    else:
        sys.stdout.write(code)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
