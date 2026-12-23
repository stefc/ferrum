"""RBJ-Biquad-Entwurf und Stabilitaetspruefung fuer FerrumOS audio_dt (Stufe A).

Parametrisiert Biquad-Filter ueber Frequenz, Q und Gain (statt roher a1/a2-
Koeffizienten), damit die Pole waehrend der Offline-Optimierung strikt im
Einheitskreis bleiben.
"""

from __future__ import annotations

import math
from dataclasses import dataclass

SAMPLE_RATE = 48_000.0


@dataclass(frozen=True)
class BiquadSpec:
    kind: str  # "hpf", "lpf", "peaking"
    freq_hz: float
    q: float
    gain_db: float = 0.0


def clamp_spec(spec: BiquadSpec, sr: float = SAMPLE_RATE) -> BiquadSpec:
    """Begrenzt RBJ-Parameter auf physikalisch sichere Bereiche."""
    nyquist = sr * 0.45
    freq = min(max(spec.freq_hz, 20.0), nyquist)
    q = min(max(spec.q, 0.25), 10.0)
    gain_db = min(max(spec.gain_db, -18.0), 18.0)
    return BiquadSpec(spec.kind, freq, q, gain_db)


def rbj_coeffs(spec: BiquadSpec, sr: float = SAMPLE_RATE) -> list[float]:
    """Berechnet normierte Biquad-Koeffizienten [b0, b1, b2, a1, a2]."""
    s = clamp_spec(spec, sr)
    w0 = 2.0 * math.pi * s.freq_hz / sr
    cos_w0 = math.cos(w0)
    sin_w0 = math.sin(w0)
    alpha = sin_w0 / (2.0 * s.q)

    if s.kind == "hpf":
        b0 = (1.0 + cos_w0) * 0.5
        b1 = -(1.0 + cos_w0)
        b2 = (1.0 + cos_w0) * 0.5
        a0 = 1.0 + alpha
        a1 = -2.0 * cos_w0
        a2 = 1.0 - alpha
    elif s.kind == "lpf":
        b0 = (1.0 - cos_w0) * 0.5
        b1 = 1.0 - cos_w0
        b2 = (1.0 - cos_w0) * 0.5
        a0 = 1.0 + alpha
        a1 = -2.0 * cos_w0
        a2 = 1.0 - alpha
    elif s.kind == "peaking":
        a = 10.0 ** (s.gain_db / 40.0)
        b0 = 1.0 + alpha * a
        b1 = -2.0 * cos_w0
        b2 = 1.0 - alpha * a
        a0 = 1.0 + alpha / a
        a1 = -2.0 * cos_w0
        a2 = 1.0 - alpha / a
    else:
        raise ValueError(f"Unbekannter Biquad-Typ: {s.kind}")

    inv_a0 = 1.0 / a0
    return [b0 * inv_a0, b1 * inv_a0, b2 * inv_a0, a1 * inv_a0, a2 * inv_a0]


def max_pole_radius(coeffs: list[float]) -> float:
    """Gibt den groessten Polradius eines Biquads [b0, b1, b2, a1, a2] zurueck."""
    _, _, _, a1, a2 = coeffs
    disc = a1 * a1 - 4.0 * a2
    if disc < 0.0:
        return math.sqrt(max(0.0, a2))
    root = math.sqrt(disc)
    return max(abs((-a1 + root) * 0.5), abs((-a1 - root) * 0.5))


def is_stable(coeffs: list[float], max_r: float = 0.9999) -> bool:
    """Jury-/Schur-Test plus explizite Polradius-Schranke."""
    if len(coeffs) != 5 or not all(math.isfinite(c) for c in coeffs):
        return False
    _, _, _, a1, a2 = coeffs
    if abs(a2) >= 1.0:
        return False
    if (1.0 + a1 + a2) <= 0.0 or (1.0 - a1 + a2) <= 0.0:
        return False
    return max_pole_radius(coeffs) < max_r
