"""1:1-Skalarspiegel der Synthese in crates/common/src/audio_dt.rs (Stufe A).

Dient als Host-Referenz fuer Offline-Optimierung (RBJ-Biquads, Drive,
Oberton-Gewichte, Huellkurven-Abklingfaktoren und Spurpegel).
"""

from __future__ import annotations

import copy
import json
from dataclasses import asdict, dataclass
from typing import Any

from rbj import SAMPLE_RATE

# Baseline-Werte exakt aus crates/common/src/audio_dt.rs
DEFAULT_CAB: list[list[list[float]]] = [
    [
        [0.992606396, -1.985212793, 0.992606396, -1.985151350, 0.985274236],
        [0.978120600, -1.897666070, 0.921895548, -1.897666070, 0.900016147],
        [1.073946418, -1.808364669, 0.801539680, -1.808364669, 0.875486097],
        [1.035796009, -1.570896846, 0.739253471, -1.570896846, 0.775049480],
        [0.062178302, 0.124356604, 0.062178302, -1.214411400, 0.463124609],
        [0.088173099, 0.176346199, 0.088173099, -0.974828412, 0.327520810],
    ],
    [
        [0.992575060, -1.985150120, 0.992575060, -1.985079699, 0.985220541],
        [0.971824763, -1.878864505, 0.911071167, -1.878864505, 0.882895930],
        [1.067441792, -1.824739704, 0.797032546, -1.824739704, 0.864474338],
        [1.033879418, -1.769825898, 0.857150275, -1.769825898, 0.891029694],
        [0.057034290, 0.114068581, 0.057034290, -1.284730621, 0.512867782],
        [0.083114038, 0.166228076, 0.083114038, -0.984245296, 0.316701448],
    ],
    [
        [0.988999458, -1.977998917, 0.988999458, -1.977866518, 0.978131315],
        [0.980963668, -1.912855215, 0.934516646, -1.912855215, 0.915480314],
        [1.031670362, -1.858198181, 0.860035124, -1.858198181, 0.891705486],
        [1.062371336, -1.707855618, 0.777348603, -1.707855618, 0.839719939],
        [0.063183176, 0.126366352, 0.063183176, -1.240444558, 0.493177263],
        [0.085655440, 0.171310881, 0.085655440, -0.991288533, 0.333910295],
    ],
]

FRETS: list[list[float]] = [
    [1.0, 0.0, 0.0, 0.0, 0.0],
    [1.0, 1.4983, 2.0, 2.51984, 0.0],
    [1.0, 1.4983, 2.0, 0.0, 0.0],
    [1.0, 1.33484, 1.7818, 2.0, 0.0],
    [1.0, 1.25992, 1.4983, 2.0, 0.0],
    [1.0, 1.18921, 1.5874, 2.0, 0.0],
    [1.0, 0.0, 0.0, 0.0, 0.0],
]
TUNING: list[list[float]] = [
    [0.9969, 0.9978, 0.9954, 0.9967, 1.0],
    [1.0045, 1.0061, 1.0053, 1.0036, 1.0],
    [0.9988, 0.9997, 0.9981, 1.0012, 1.0],
]
WEIGHTS: list[float] = [1.0, 0.84, 0.75, 0.59, 0.45]


@dataclass
class GuitarLanePreset:
    spread: int
    vibrato_speed: float
    depth: float
    drive: float
    level: float


@dataclass
class GuitarTonePreset:
    single_depth: float = 0.011
    single_drive: float = 4.5
    single_level: float = 0.167
    edge_pitch: float = 0.0105
    ramp_slope: float = 0.009
    bright_base: float = 0.37
    bright_attack: float = 0.45
    h1_gain: float = 0.68
    h2_gain: float = 0.95
    spike_gain: float = 0.68
    h3_gain: float = 0.65
    tri_gain: float = 0.5
    pick_lp: float = 0.14
    pick_gain: float = 0.37
    tight_lp: float = 0.048
    tight_sub: float = 0.94
    tube_base: float = 0.79
    tube_env: float = 0.35
    tube_bias: float = 0.115
    tube_dc: float = 0.1145
    mids_lp: float = 0.42
    post_drive: float = 2.5
    post_mids_sub: float = 0.73
    post_tight_mix: float = 0.24
    mid_lp: float = 0.188
    post_presence: float = 0.73
    bend_decay: float = 0.99986
    edge_decay: float = 0.99815
    attack_decay: float = 0.99989
    env_decay: float = 0.9999915


@dataclass
class BassTonePreset:
    edge_pitch: float = 0.014
    sub_normal: float = 0.37
    sub_pedal: float = 0.076
    h2_gain: float = 0.82
    h3_gain: float = 0.95
    h4_gain: float = 0.43
    h5_gain: float = 0.31
    bite_base: float = 0.57
    noise_gain: float = 0.31
    amp_drive: float = 1.09
    clean_lp: float = 0.095
    clean_mix: float = 0.58
    body_mix: float = 0.39
    bite_mix: float = 0.32
    edge_decay: float = 0.99872
    attack_decay: float = 0.99982
    env_decay: float = 0.999978
    level: float = 0.243


@dataclass
class StageAPreset:
    cab: list[list[list[float]]]
    guitar_lanes: list[GuitarLanePreset]
    guitar_tone: GuitarTonePreset
    bass_tone: BassTonePreset

    def to_dict(self) -> dict[str, Any]:
        return asdict(self)

    def clone(self) -> "StageAPreset":
        return copy.deepcopy(self)

    def save_json(self, path: str) -> None:
        with open(path, "w", encoding="utf-8") as fh:
            json.dump(self.to_dict(), fh, indent=2)
            fh.write("\n")

    @classmethod
    def load_json(cls, path: str) -> "StageAPreset":
        with open(path, "r", encoding="utf-8") as fh:
            raw = json.load(fh)
        return cls(
            cab=raw["cab"],
            guitar_lanes=[GuitarLanePreset(**g) for g in raw["guitar_lanes"]],
            guitar_tone=GuitarTonePreset(**raw["guitar_tone"]),
            bass_tone=BassTonePreset(**raw["bass_tone"]),
        )


def baseline_preset() -> StageAPreset:
    return StageAPreset(
        cab=copy.deepcopy(DEFAULT_CAB),
        guitar_lanes=[
            GuitarLanePreset(91, 5.2, 0.0015, 2.95, 0.212),
            GuitarLanePreset(117, 4.65, 0.0015, 3.16, 0.212),
            GuitarLanePreset(72, 6.1, 0.0015, 3.63, 0.230),
        ],
        guitar_tone=GuitarTonePreset(),
        bass_tone=BassTonePreset(),
    )


def sine(phase: float) -> float:
    t = 0.5 - phase
    y = 16.0 * t * (0.5 - abs(t))
    return y + 0.225 * (y * abs(y) - y)


def advance(phase: float, hz: float) -> float:
    z = phase + hz * (1.0 / SAMPLE_RATE)
    return z - 1.0 if z >= 1.0 else z


def sat(x: float) -> float:
    a = -3.0 if x < -3.0 else (3.0 if x > 3.0 else x)
    a2 = a * a
    return a * (27.0 + a2) / (27.0 + 9.0 * a2)


def _noise(seed: int) -> tuple[int, float]:
    x = seed & 0xFFFF_FFFF
    x ^= (x << 13) & 0xFFFF_FFFF
    x ^= x >> 17
    x ^= (x << 5) & 0xFFFF_FFFF
    return x, (x >> 8) * (1.0 / 8_388_608.0) - 1.0


def render_guitar_note(
    preset: StageAPreset,
    model: int,
    freq: float,
    frames: int,
    velocity: float = 0.96,
    shape: int = 2,  # POWER
    seed: int = 31943,
) -> list[float]:
    lp = preset.guitar_lanes[model]
    t = preset.guitar_tone
    cab = preset.cab[model]
    solo = shape == 6

    speed = lp.vibrato_speed
    depth = t.single_depth if solo else lp.depth
    drive = t.single_drive if solo else lp.drive
    level = t.single_level if solo else lp.level

    phase = [0.0] * 5
    eq = [[0.0, 0.0] for _ in range(6)]
    f0 = f1 = f2 = f3 = 0.0
    env = attack = edge = bend = 1.0
    vibrato = 0.0
    out: list[float] = []

    for age in range(frames):
        seed, n = _noise(seed)
        vibrato = advance(vibrato, speed)
        wobble = depth * (1.0 - bend) * sine(vibrato)
        pitch = freq * (1.0 + t.edge_pitch * edge + wobble)
        total = 0.0
        for j in range(5):
            ratio = FRETS[shape][j]
            if ratio == 0.0:
                break
            lag = j * lp.spread
            if age < lag:
                continue
            p = advance(phase[j], pitch * ratio * TUNING[model][j])
            phase[j] = p
            p2 = p + p
            if p2 >= 1.0:
                p2 -= 1.0
            p3 = p2 + p
            if p3 >= 1.0:
                p3 -= 1.0
            ramp = min((age - lag) * t.ramp_slope, 1.0)
            bright = t.bright_base + t.bright_attack * attack
            tri = 1.0 - 4.0 * abs(p - 0.5)
            spike = max(1.0 - 20.0 * abs(p - 0.23), 0.0)
            string = t.h1_gain * sine(p) + bright * (
                t.h2_gain * sine(p2) + t.spike_gain * spike + t.h3_gain * sine(p3) + t.tri_gain * tri
            )
            total += WEIGHTS[j] * ramp * string

        f0 += t.pick_lp * (n - f0)
        pick = n - f0
        pre = total + t.pick_gain * pick * edge
        f1 += t.tight_lp * (pre - f1)
        tight = pre - t.tight_sub * f1
        tube = sat(drive * tight * (t.tube_base + t.tube_env * env) * velocity + t.tube_bias) - t.tube_dc
        f2 += t.mids_lp * (tube - f2)
        post = sat(t.post_drive * (tube - t.post_mids_sub * f2) + t.post_tight_mix * tight)
        f3 += t.mid_lp * (post - f3)
        x = post + t.post_presence * (post - f3)
        for j in range(6):
            c = cab[j]
            y = c[0] * x + eq[j][0]
            eq[j][0] = c[1] * x - c[3] * y + eq[j][1]
            eq[j][1] = c[2] * x - c[4] * y
            x = y
        bend *= t.bend_decay
        edge *= t.edge_decay
        attack *= t.attack_decay
        env *= t.env_decay
        out.append(x * level * env * velocity)
    return out


def render_bass_note(
    preset: StageAPreset,
    freq: float,
    frames: int,
    velocity: float = 1.0,
    shape: int = 0,  # ONE
    seed: int = 31943,
) -> list[float]:
    bp = preset.bass_tone
    phase = [0.0] * 5
    f0 = 0.0
    env = attack = edge = 1.0
    sub = bp.sub_pedal if shape == 8 else bp.sub_normal
    out: list[float] = []

    for _ in range(frames):
        seed, n = _noise(seed)
        f = freq * (1.0 + bp.edge_pitch * edge)
        muls = (1.0, 2.001, 3.006, 4.012, 5.025)
        vals = []
        for j, mul in enumerate(muls):
            phase[j] = advance(phase[j], f * mul)
            vals.append(sine(phase[j]))
        a, b, c, d, e = vals
        body = sub * a + bp.h2_gain * b + bp.h3_gain * c
        bite = (bp.h4_gain * d + bp.h5_gain * e) * (bp.bite_base + attack) + bp.noise_gain * n * edge
        amp = sat(bp.amp_drive * (body + bite) * velocity)
        f0 += bp.clean_lp * (amp - f0)
        edge *= bp.edge_decay
        attack *= bp.attack_decay
        env *= bp.env_decay
        out.append((bp.clean_mix * f0 + bp.body_mix * body + bp.bite_mix * bite) * env * velocity * bp.level)
    return out
