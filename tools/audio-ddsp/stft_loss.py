"""Multi-Scale-STFT-Loss, RMS-Hüllkurven-Loss und WAV-Helfer (reine Stdlib)."""

from __future__ import annotations

import cmath
import math
import struct
import wave
from typing import Sequence

DEFAULT_FFT_SIZES: tuple[int, ...] = (256, 512, 1024, 2048)


def _bit_reverse_permute(buf: list[complex]) -> None:
    n = len(buf)
    j = 0
    for i in range(1, n):
        bit = n >> 1
        while j & bit:
            j ^= bit
            bit >>= 1
        j ^= bit
        if i < j:
            buf[i], buf[j] = buf[j], buf[i]


def fft_radix2(samples: Sequence[float]) -> list[complex]:
    """Iterativer Radix-2 Cooley-Tukey-FFT (Laenge muss Zweierpotenz sein)."""
    n = len(samples)
    buf = [complex(x, 0.0) for x in samples]
    _bit_reverse_permute(buf)
    length = 2
    while length <= n:
        half = length >> 1
        angle = -2.0 * math.pi / length
        w_len = cmath.exp(complex(0.0, angle))
        for start in range(0, n, length):
            w = 1.0 + 0.0j
            for k in range(half):
                u = buf[start + k]
                v = buf[start + k + half] * w
                buf[start + k] = u + v
                buf[start + k + half] = u - v
                w *= w_len
        length <<= 1
    return buf


def hann_window(n: int) -> list[float]:
    if n <= 1:
        return [1.0] * n
    scale = 2.0 * math.pi / (n - 1)
    return [0.5 - 0.5 * math.cos(scale * i) for i in range(n)]


def stft_magnitude(
    signal: Sequence[float],
    n_fft: int,
    hop: int | None = None,
) -> list[list[float]]:
    if hop is None:
        hop = max(1, n_fft // 4)
    win = hann_window(n_fft)
    frames: list[list[float]] = []
    if len(signal) < n_fft:
        padded = [0.0] * n_fft
        for i, v in enumerate(signal):
            padded[i] = v * win[i]
        spec = fft_radix2(padded)
        frames.append([abs(spec[k]) for k in range(n_fft // 2 + 1)])
        return frames

    for start in range(0, len(signal) - n_fft + 1, hop):
        frame = [signal[start + i] * win[i] for i in range(n_fft)]
        spec = fft_radix2(frame)
        frames.append([abs(spec[k]) for k in range(n_fft // 2 + 1)])
    return frames


def single_scale_stft_loss(
    pred: Sequence[float],
    target: Sequence[float],
    n_fft: int,
    eps: float = 1e-6,
) -> float:
    """Kombiniert spektrale Konvergenz und Log-Magnituden-L1-Fehler."""
    mp = stft_magnitude(pred, n_fft)
    mt = stft_magnitude(target, n_fft)
    n_frames = min(len(mp), len(mt))
    if n_frames == 0:
        return 0.0
    n_bins = len(mp[0])

    num_sq = 0.0
    den_sq = 0.0
    log_l1 = 0.0
    for f in range(n_frames):
        pf = mp[f]
        tf = mt[f]
        for b in range(n_bins):
            p = pf[b]
            t = tf[b]
            diff = t - p
            num_sq += diff * diff
            den_sq += t * t
            log_l1 += abs(math.log(t + eps) - math.log(p + eps))

    sc = math.sqrt(num_sq) / (math.sqrt(den_sq) + eps)
    log_mag = log_l1 / (n_frames * n_bins)
    return sc + log_mag


def rms_envelope_loss(
    pred: Sequence[float],
    target: Sequence[float],
    frame_len: int = 480,
) -> float:
    """RMS-Huellkurven-Abstand (10 ms Raster bei 48 kHz)."""
    n = min(len(pred), len(target))
    if n < frame_len:
        return 0.0
    total = 0.0
    count = 0
    for start in range(0, n - frame_len + 1, frame_len):
        p_sq = 0.0
        t_sq = 0.0
        for i in range(frame_len):
            pv = pred[start + i]
            tv = target[start + i]
            p_sq += pv * pv
            t_sq += tv * tv
        total += abs(math.sqrt(p_sq / frame_len) - math.sqrt(t_sq / frame_len))
        count += 1
    return total / max(1, count)


def multi_scale_loss(
    pred: Sequence[float],
    target: Sequence[float],
    fft_sizes: Sequence[int] = DEFAULT_FFT_SIZES,
    rms_weight: float = 1.0,
) -> float:
    stft = sum(single_scale_stft_loss(pred, target, n) for n in fft_sizes) / len(fft_sizes)
    rms = rms_envelope_loss(pred, target)
    return stft + rms_weight * rms


def read_wav_mono(path: str) -> tuple[list[float], int]:
    """Liest 16-Bit-PCM-WAV (Mono oder Stereo -> gemittelt) als float [-1, 1]."""
    with wave.open(path, "rb") as wf:
        ch = wf.getnchannels()
        sw = wf.getsampwidth()
        sr = wf.getframerate()
        n_frames = wf.getnframes()
        raw = wf.readframes(n_frames)
    if sw != 2:
        raise ValueError(f"Nur 16-Bit-PCM-WAV unterstuetzt (gefunden: {sw * 8}-Bit)")
    samples = struct.unpack(f"<{n_frames * ch}h", raw)
    if ch == 1:
        return [s / 32768.0 for s in samples], sr
    inv = 1.0 / (32768.0 * ch)
    return [sum(samples[i * ch : (i + 1) * ch]) * inv for i in range(n_frames)], sr
