"""Offline-Optimierer fuer Stufe A (globale / spurbezogene Presets).

Arbeitet mit Multi-Scale-STFT-Loss + RMS-Huellkurven-Loss und nutzt
reine Python-Stdlib (keine ML-Abhaengigkeit erforderlich).
"""

from __future__ import annotations

import argparse
import sys
from typing import Callable

from codegen_rust import emit_rust
from dsp_model import (
    StageAPreset,
    baseline_preset,
    render_bass_note,
    render_guitar_note,
)
from rbj import is_stable
from stft_loss import multi_scale_loss, read_wav_mono


def _clamp(val: float, lo: float, hi: float) -> float:
    return lo if val < lo else (hi if val > hi else val)


def _guitar_params(preset: StageAPreset, model: int) -> list[tuple[str, float, float, float, Callable[[StageAPreset, float], None]]]:
    g = preset.guitar_lanes[model]
    t = preset.guitar_tone
    return [
        ("drive", g.drive, 1.0, 8.0, lambda p, v: setattr(p.guitar_lanes[model], "drive", v)),
        ("level", g.level, 0.05, 0.5, lambda p, v: setattr(p.guitar_lanes[model], "level", v)),
        ("bright_base", t.bright_base, 0.1, 0.9, lambda p, v: setattr(p.guitar_tone, "bright_base", v)),
        ("post_drive", t.post_drive, 1.0, 5.0, lambda p, v: setattr(p.guitar_tone, "post_drive", v)),
        ("post_presence", t.post_presence, 0.1, 1.5, lambda p, v: setattr(p.guitar_tone, "post_presence", v)),
    ]


def _bass_params(preset: StageAPreset) -> list[tuple[str, float, float, float, Callable[[StageAPreset, float], None]]]:
    b = preset.bass_tone
    return [
        ("amp_drive", b.amp_drive, 0.5, 3.0, lambda p, v: setattr(p.bass_tone, "amp_drive", v)),
        ("level", b.level, 0.05, 0.5, lambda p, v: setattr(p.bass_tone, "level", v)),
        ("clean_mix", b.clean_mix, 0.1, 1.0, lambda p, v: setattr(p.bass_tone, "clean_mix", v)),
        ("body_mix", b.body_mix, 0.1, 1.0, lambda p, v: setattr(p.bass_tone, "body_mix", v)),
        ("bite_mix", b.bite_mix, 0.05, 0.8, lambda p, v: setattr(p.bass_tone, "bite_mix", v)),
    ]


def optimize_stage_a(
    target: list[float],
    lane: str,
    preset: StageAPreset,
    freq: float = 132.0,
    rounds: int = 3,
    fft_sizes: tuple[int, ...] = (256, 512, 1024),
) -> tuple[StageAPreset, float, float]:
    n = len(target)
    best = preset.clone()

    def eval_preset(cand: StageAPreset) -> float:
        if lane == "bass":
            pred = render_bass_note(cand, freq=freq, frames=n)
        else:
            model = {"left": 0, "right": 1, "lead": 2}[lane]
            pred = render_guitar_note(cand, model=model, freq=freq, frames=n)
        return multi_scale_loss(pred, target, fft_sizes=fft_sizes)

    initial_loss = eval_preset(best)
    best_loss = initial_loss
    step_scales = [0.25, 0.10, 0.04, 0.015]

    for r in range(rounds):
        scale = step_scales[min(r, len(step_scales) - 1)]
        specs = _bass_params(best) if lane == "bass" else _guitar_params(best, {"left": 0, "right": 1, "lead": 2}[lane])
        for name, cur_val, lo, hi, setter in specs:
            delta = (hi - lo) * scale
            improved = False
            for sign in (1.0, -1.0):
                trial = best.clone()
                new_val = _clamp(cur_val + sign * delta, lo, hi)
                setter(trial, new_val)
                loss = eval_preset(trial)
                if loss < best_loss:
                    best = trial
                    best_loss = loss
                    cur_val = new_val
                    improved = True
                    break
            if improved:
                print(f"[round {r + 1}] {name} -> {cur_val:.5f}  loss={best_loss:.5f}")
    return best, initial_loss, best_loss


def run_self_test() -> int:
    base = baseline_preset()
    for m, stages in enumerate(base.cab):
        for j, c in enumerate(stages):
            if not is_stable(c):
                print(f"FEHLER: Basis-Biquad instabil CAB[{m}][{j}]", file=sys.stderr)
                return 1

    # Synthetische Ziel-Aufnahme mit leicht verschobenem Guitar-Drive & Level
    target_preset = base.clone()
    target_preset.guitar_lanes[0].drive = 4.1
    target_preset.guitar_lanes[0].level = 0.28
    frames = 4096
    target = render_guitar_note(target_preset, model=0, freq=132.0, frames=frames)

    opt, loss_before, loss_after = optimize_stage_a(
        target, lane="left", preset=base, freq=132.0, rounds=3, fft_sizes=(256, 512)
    )
    print(f"Self-Test left: loss {loss_before:.5f} -> {loss_after:.5f}")
    if not (loss_after < loss_before):
        print("FEHLER: Loss wurde im Self-Test nicht reduziert!", file=sys.stderr)
        return 1

    rust_code = emit_rust(opt)
    assert "const CAB:" in rust_code and "const GUITAR_LANES:" in rust_code
    print("Rust-Codegen OK (", len(rust_code.splitlines()), "Zeilen )")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Stufe-A-Parameter-Optimierung fuer audio_dt.rs")
    parser.add_argument("--self-test", action="store_true", help="Synthetischer End-to-End-Selbsttest.")
    parser.add_argument("--target", help="Pfad zur Ziel-WAV-Datei (16-Bit-PCM, 48 kHz).")
    parser.add_argument("--lane", choices=["left", "right", "lead", "bass"], default="left")
    parser.add_argument("--freq", type=float, default=132.0, help="Grundfrequenz des Testsegments in Hz.")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--in-json", help="Start-Preset als JSON (Standard: Baseline).")
    parser.add_argument("--out-json", help="Optimiertes Preset als JSON speichern.")
    parser.add_argument("--out-rust", help="Optimiertes Preset als Rust-const-Datei speichern.")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    if not args.target:
        parser.error("--target oder --self-test ist erforderlich.")

    target, sr = read_wav_mono(args.target)
    if sr != 48_000:
        print(f"WARNUNG: Ziel-WAV hat {sr} Hz statt 48000 Hz.", file=sys.stderr)
    start = StageAPreset.load_json(args.in_json) if args.in_json else baseline_preset()
    opt, loss_before, loss_after = optimize_stage_a(
        target, lane=args.lane, preset=start, freq=args.freq, rounds=args.rounds
    )
    print(f"Fertig ({args.lane}): loss {loss_before:.5f} -> {loss_after:.5f}")
    if args.out_json:
        opt.save_json(args.out_json)
    if args.out_rust:
        with open(args.out_rust, "w", encoding="utf-8") as fh:
            fh.write(emit_rust(opt))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
