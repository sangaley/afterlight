#!/usr/bin/env python3
"""Build the game's combat sounds.

    python3 tools/audio/build_sfx.py            # writes assets/audio/{weapons,impacts}/*.ogg
    python3 tools/audio/build_sfx.py --wav DIR  # also keeps .wav copies there (macOS can't play ogg)

Every weapon gets its own voice, made here from first principles (tuned
thumps, shaped noise, struck-metal partials, sweeps) and, where a blast wants
real air in it, layered over the recordings already in assets/audio (see
CREDITS.md). Nothing is downloaded. The same seed gives the same files.

Needs numpy, ffmpeg (to read the recordings) and oggenc.
"""
import os
import subprocess
import sys
import wave

import numpy as np

SR = 44100
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
AUDIO = os.path.join(ROOT, "assets", "audio")
rng = np.random.default_rng(20261223)


# ---------------------------------------------------------------- pieces

def t_of(seconds):
    return np.arange(int(seconds * SR)) / SR


def noise(seconds):
    return rng.standard_normal(int(seconds * SR))


def band(x, lo=None, hi=None, slope=2.0):
    """Keep lo..hi Hz, rolling off outside by `slope` octave-powers."""
    n = len(x)
    spec = np.fft.rfft(x)
    f = np.fft.rfftfreq(n, 1 / SR)
    gain = np.ones_like(f)
    if lo:
        gain *= 1.0 / np.sqrt(1.0 + (lo / np.maximum(f, 1e-3)) ** (2 * slope))
    if hi:
        gain *= 1.0 / np.sqrt(1.0 + (f / hi) ** (2 * slope))
    return np.fft.irfft(spec * gain, n)


def decay(seconds, tau, attack=0.0008):
    """A hit's shape: up in `attack`, down with time constant `tau`."""
    t = t_of(seconds)
    return np.minimum(t / attack, 1.0) * np.exp(-t / tau)


def sweep(seconds, f0, f1, curve=4.0):
    """A sine falling (or rising) from f0 to f1, fast at first."""
    t = t_of(seconds)
    f = f1 + (f0 - f1) * np.exp(-curve * t / seconds)
    return np.sin(2 * np.pi * np.cumsum(f) / SR)


def closing(x, f_open, f_shut, tau):
    """A low-pass that shuts over time: how a blast loses its top."""
    out = np.empty_like(x)
    y = 0.0
    t = np.arange(len(x)) / SR
    fc = f_shut + (f_open - f_shut) * np.exp(-t / tau)
    a = 1.0 - np.exp(-2 * np.pi * fc / SR)
    for i in range(len(x)):
        y += a[i] * (x[i] - y)
        out[i] = y
    return out


def struck(seconds, partials, tau, spread=0.0):
    """Struck metal: partials that aren't harmonics, the high ones dying first."""
    t = t_of(seconds)
    out = np.zeros_like(t)
    for k, (f, amp) in enumerate(partials):
        f = f * (1.0 + spread * rng.uniform(-1, 1))
        out += amp * np.sin(2 * np.pi * f * t + rng.uniform(0, 6.28)) * np.exp(-t / (tau / (1 + 0.6 * k)))
    return out


def crackle(seconds, rate, lo, hi):
    """Sparse clicks: debris, arcing."""
    n = int(seconds * SR)
    x = np.zeros(n)
    hits = rng.random(n) < rate / SR
    x[hits] = rng.uniform(-1, 1, hits.sum())
    return band(x, lo, hi)


def room(x, seconds=0.9, wet=0.18, lo=120, hi=5000):
    """A short tail, so a sound happens somewhere and not in a box."""
    ir = noise(seconds) * np.exp(-t_of(seconds) / (seconds / 5.0))
    ir = band(ir, lo, hi)
    ir /= np.sqrt(np.sum(ir ** 2))
    n = len(x) + len(ir) - 1
    size = 1 << (n - 1).bit_length()
    tail = np.fft.irfft(np.fft.rfft(x, size) * np.fft.rfft(ir, size), size)[:n]
    out = np.zeros(n)
    out[: len(x)] = x
    return out + wet * tail


def mix(*layers):
    """Sum (signal, gain, delay_seconds) layers of any lengths."""
    end = max(len(s) + int(d * SR) for s, _, d in layers)
    out = np.zeros(end)
    for s, g, d in layers:
        at = int(d * SR)
        out[at : at + len(s)] += g * s
    return out


def finish(x, drive=1.6, fade=0.03, peak=0.89):
    """Saturate (the weight comes from here), fade the end, set the peak."""
    x = x / (np.max(np.abs(x)) + 1e-9)
    x = np.tanh(drive * x) / np.tanh(drive)
    n = int(fade * SR)
    x[-n:] *= np.linspace(1, 0, n) ** 2
    x[: int(0.0005 * SR)] *= np.linspace(0, 1, int(0.0005 * SR))
    return x / np.max(np.abs(x)) * peak


def carry(x, keep=0.35, growl=0.9):
    """Make low weight survive small speakers, which play nothing under ~150 Hz:
    ease the sub down and put its overtones where they can be heard."""
    low = band(x, None, 130)
    size = np.max(np.abs(low)) + 1e-9
    over = band(np.tanh(4.0 * low / size) * size, 170, 1100)
    return x - (1.0 - keep) * low + growl * over


def recording(rel, seconds=None):
    """One of the licensed recordings, mono at SR."""
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", os.path.join(AUDIO, rel), "-f", "s16le", "-ac", "1", "-ar", str(SR), "-"],
        check=True, capture_output=True,
    ).stdout
    x = np.frombuffer(raw, dtype=np.int16).astype(np.float64) / 32768.0
    if seconds:
        x = x[: int(seconds * SR)]
    return x / (np.max(np.abs(x)) + 1e-9)


# ---------------------------------------------------------------- weapons

def cannon(v):
    """A big gun: the thump you feel, the crack, the barrel's roar after."""
    low = 82 - 6 * v
    thump = sweep(0.5, low * 2.1, low * 0.5) * decay(0.5, 0.11)
    crack = band(noise(0.09), 1400, 9000) * decay(0.09, 0.012)
    roar = closing(band(noise(0.7), 90, None), 5200, 240, 0.09) * decay(0.7, 0.16)
    real = recording("weapons/heavy_cannon_2.mp3", 0.9)
    return finish(room(carry(mix((thump, 1.0, 0), (crack, 0.7, 0), (roar, 0.9, 0.004), (real, 0.45, 0)), 0.5), 1.1, 0.22), 2.2)


def gun_light(v):
    """The gun as it comes, 60 mm: a hard bark with little behind it."""
    thump = sweep(0.2, 330 - 18 * v, 92) * decay(0.2, 0.04)
    crack = band(noise(0.06), 1700, 10000) * decay(0.06, 0.008)
    bark = closing(band(noise(0.3), 220, None), 4800, 420, 0.04) * decay(0.3, 0.055)
    return finish(room(mix((thump, 1.0, 0), (crack, 0.7, 0), (bark, 0.9, 0.001)), 0.6, 0.16, 200, 5000), 2.1)


def gun_big(v):
    """340 mm and up: the slam, then it rolls off across nothing at all."""
    thump = sweep(1.0, 125 - 8 * v, 30, 3.5) * decay(1.0, 0.24)
    crack = band(noise(0.14), 900, 7000) * decay(0.14, 0.02)
    roar = closing(band(noise(1.6), 70, None), 4200, 170, 0.16) * decay(1.6, 0.36)
    breech = struck(0.5, [(310, 1.0), (742, 0.6), (1190, 0.4)], 0.1, 0.03)
    real = recording("weapons/heavy_cannon_2.mp3", 1.2)
    layers = mix((thump, 1.0, 0), (crack, 0.7, 0), (roar, 1.0, 0.006), (real, 0.35, 0), (breech, 0.12, 0.28))
    return finish(room(carry(layers, 0.5), 1.8, 0.28), 2.5, 0.3)


def railgun(v):
    """A slug past the speed of sound: a snap, a whip-crack, the rails ringing."""
    snap = band(noise(0.02), 3000, None) * decay(0.02, 0.0025)
    zap = sweep(0.11, 7200 - 500 * v, 700, 6.0) * decay(0.11, 0.03)
    ring = struck(0.5, [(2130, 1.0), (3410, 0.7), (5190, 0.5), (7650, 0.3)], 0.12, 0.02)
    punch = sweep(0.16, 150, 52) * decay(0.16, 0.045)
    hiss = band(noise(0.35), 5000, None) * decay(0.35, 0.09)
    return finish(room(mix((snap, 1.0, 0), (zap, 0.6, 0.001), (ring, 0.22, 0.004), (punch, 0.85, 0), (hiss, 0.16, 0.01)), 0.8, 0.2, 400, 9000), 1.8)


def coilgun(v):
    """Magnets, not powder: a tight thunk and the coils letting go."""
    thunk = sweep(0.22, 230 - 14 * v, 74) * decay(0.22, 0.05)
    t = t_of(0.26)
    f = 96 + 150 * np.exp(-t / 0.05)
    phase = 2 * np.pi * np.cumsum(f) / SR
    whum = (np.sin(phase) + 0.5 * np.sin(2 * phase) + 0.33 * np.sin(3 * phase)) * decay(0.26, 0.07, 0.004)
    tick = band(noise(0.03), 2200, 8000) * decay(0.03, 0.005)
    return finish(room(mix((thunk, 1.0, 0), (band(whum, None, 1500), 0.55, 0), (tick, 0.4, 0)), 0.5, 0.12), 1.7)


def gatling(v):
    """One round of many: short, dry and hard, so a burst is a burst."""
    thump = sweep(0.07, 250 - 12 * v, 110) * decay(0.07, 0.016)
    tick = band(noise(0.05), 1800 + 200 * v, 9500) * decay(0.05, 0.007)
    body = band(noise(0.09), 300, 1600) * decay(0.09, 0.02)
    return finish(mix((thump, 0.9, 0), (tick, 0.75, 0), (body, 0.5, 0.001)), 2.0, 0.02)


def laser(v):
    """A beam held on: a steady tone with heat on top, in and out without a click."""
    secs = 1.7
    t = t_of(secs)
    base = 370 + 60 * v
    tone = sum(np.sin(2 * np.pi * base * m * (1 + d) * t) / m for m in (1, 2, 3, 5) for d in (-0.004, 0.004))
    tone = band(tone, 200, 3200)
    sizzle = band(noise(secs), 4500, 11000) * (0.6 + 0.4 * np.sin(2 * np.pi * (53 + 9 * v) * t))
    shape = np.minimum(t / 0.035, 1.0) * np.minimum((secs - t) / 0.4, 1.0)
    strike = band(noise(0.06), 2500, None) * decay(0.06, 0.012)
    return finish(mix((tone * shape, 0.5, 0), (sizzle * shape, 0.3, 0), (strike, 0.5, 0)), 1.2, 0.05, 0.8)


def plasma(v):
    """A bolt of something hot leaving: a bloom, then it tears away."""
    secs = 0.7
    t = t_of(secs)
    whoosh = closing(band(noise(secs), 200, None), 3800 - 300 * v, 320, 0.16) * np.minimum(t / 0.02, 1.0) * np.exp(-t / 0.2)
    bloom = sweep(secs, 190, 58, 3.0) * decay(secs, 0.14, 0.006)
    fizz = crackle(secs, 900, 1800, 7000) * np.exp(-t / 0.25)
    wobble = np.sin(2 * np.pi * (240 + 20 * v) * t + 6 * np.sin(2 * np.pi * 31 * t)) * decay(secs, 0.12, 0.004)
    return finish(room(mix((whoosh, 0.9, 0), (bloom, 0.9, 0), (fizz, 0.5, 0.01), (band(wobble, None, 2000), 0.35, 0)), 0.8, 0.2), 1.6)


def ion(v):
    """A discharge: arcing, and the mains-hum of it underneath."""
    secs = 0.5
    t = t_of(secs)
    arcs = crackle(secs, 2600, 1500, 9000) * np.exp(-t / 0.13)
    buzz = np.sign(np.sin(2 * np.pi * (118 + 8 * v) * t)) * (0.5 + 0.5 * np.sign(np.sin(2 * np.pi * 37 * t)))
    buzz = band(buzz, 100, 2600) * decay(secs, 0.11, 0.002)
    snap = band(noise(0.025), 2500, None) * decay(0.025, 0.004)
    drop = sweep(0.2, 2600, 300, 5.0) * decay(0.2, 0.05)
    return finish(room(mix((arcs, 0.9, 0), (buzz, 0.55, 0), (snap, 0.8, 0), (drop, 0.3, 0)), 0.6, 0.15, 300, 8000), 1.6)


def emp(_):
    """A pulse: the air going out of the room, then everything electrical complaining."""
    secs = 1.2
    t = t_of(secs)
    drop = sweep(secs, 210, 27, 3.5) * decay(secs, 0.3, 0.01)
    ringmod = np.sin(2 * np.pi * 740 * t) * np.sin(2 * np.pi * 93 * t) * decay(secs, 0.2, 0.01)
    whine = sweep(0.5, 900, 5200, 2.0) * np.minimum(t_of(0.5) / 0.3, 1.0) ** 2 * np.minimum((0.5 - t_of(0.5)) / 0.01, 1.0)
    arcs = crackle(secs, 700, 2000, 8000) * np.exp(-t / 0.4)
    return finish(room(mix((drop, 1.0, 0), (ringmod, 0.3, 0), (whine, 0.14, 0), (arcs, 0.35, 0.45)), 1.2, 0.25), 1.9)


def missile(v, heavy=False):
    """A motor lighting and going away from you."""
    secs = 1.5 if heavy else 1.0
    t = t_of(secs)
    pop = sweep(0.12, 170 if heavy else 230, 60) * decay(0.12, 0.03)
    hiss = closing(band(noise(secs), 250 if heavy else 400, None), 5200 - 300 * v, 500, secs * 0.45)
    hiss *= np.minimum(t / 0.03, 1.0) * np.exp(-t / (secs * 0.36))
    rumble = band(noise(secs), 45, 240 if heavy else 320) * np.minimum(t / 0.05, 1.0) * np.exp(-t / (secs * 0.3))
    flutter = 1.0 + 0.18 * np.sin(2 * np.pi * (23 + 4 * v) * t)
    return finish(room(mix((pop, 0.8, 0), (hiss * flutter, 0.9, 0.01), (rumble * flutter, 1.0 if heavy else 0.6, 0.01)), 1.0, 0.2), 1.7, 0.2)


def cluster(v):
    """Small rockets ripple-fired."""
    one = [missile(v + k)[: int(0.45 * SR)] * decay(0.45, 0.14, 0.002) for k in range(3)]
    return finish(mix((one[0], 1.0, 0), (one[1], 0.85, 0.07 + 0.01 * v), (one[2], 0.8, 0.15 + 0.01 * v)), 1.3, 0.1)


# ---------------------------------------------------------------- impacts

def hull_hit(v):
    """A round into plate: a thud you feel through the deck and the plate answering."""
    thud = sweep(0.14, 260 - 20 * v, 64) * decay(0.14, 0.035)
    base = [520, 610, 450, 700][v % 4]
    clank = struck(0.3, [(base, 1.0), (base * 2.32, 0.7), (base * 3.9, 0.45), (base * 5.63, 0.3), (base * 8.1, 0.15)], 0.07, 0.03)
    grit = band(noise(0.06), 900, 7000) * decay(0.06, 0.01)
    return finish(room(mix((thud, 1.0, 0), (clank, 0.4, 0.001), (grit, 0.45, 0)), 0.5, 0.2, 150, 4000), 1.9, 0.05)


def blast(seconds, sub_from, sub_tau, top, shut_tau, grit_rate, real=None, real_gain=0.0):
    t = t_of(seconds)
    sub = sweep(seconds, sub_from, sub_from * 0.32, 3.0) * decay(seconds, sub_tau, 0.003)
    body = closing(band(noise(seconds), 60, None), top, 160, shut_tau) * decay(seconds, seconds * 0.24, 0.002)
    snap = band(noise(0.05), 1200, None) * decay(0.05, 0.008)
    grit = crackle(seconds, grit_rate, 1200, 8000) * np.minimum(t / 0.08, 1.0) * np.exp(-t / (seconds * 0.35))
    layers = [(sub, 1.0, 0), (body, 1.2, 0.002), (snap, 0.5, 0), (grit, 0.35, 0.05)]
    if real is not None:
        layers.append((real, real_gain, 0))
    return carry(mix(*layers))


def explosion_small(v):
    """A block or a module going."""
    real = recording(f"impacts/explosion_{1 + v % 2}.ogg", 0.8)
    return finish(room(blast(0.7, 150 - 10 * v, 0.1, 5200, 0.07, 500, real, 0.5), 0.9, 0.22), 2.1, 0.1)


def explosion_medium(v):
    """A magazine or a reactor: the same, with a floor to it."""
    real = recording("impacts/explosion_deep.mp3", 1.6)
    return finish(room(blast(1.5, 105 - 8 * v, 0.24, 4200, 0.13, 800, real, 0.6), 1.4, 0.26), 2.3, 0.25)


def explosion_large(v):
    """A ship: a long blast, then what's left of it coming apart."""
    real = recording("impacts/explosion_large.mp3", 3.2)
    first = blast(3.0, 84 - 6 * v, 0.5, 3600, 0.22, 1100, real, 0.7)
    second = blast(1.2, 120, 0.2, 3000, 0.1, 600) * 0.6
    groan = band(noise(2.4), 50, 260) * decay(2.4, 0.9, 0.3)
    return finish(room(mix((first, 1.0, 0), (second, 0.5, 0.42 + 0.1 * v), (carry(groan), 0.35, 0.5)), 2.2, 0.3), 2.4, 0.6)


# ---------------------------------------------------------------- build

SOUNDS = [
    ("weapons/gun_light", gun_light, 3),
    ("weapons/cannon", cannon, 3),
    ("weapons/gun_big", gun_big, 2),
    ("weapons/railgun", railgun, 2),
    ("weapons/coilgun", coilgun, 2),
    ("weapons/gatling", gatling, 3),
    ("weapons/laser_beam", laser, 2),
    ("weapons/plasma", plasma, 2),
    ("weapons/ion", ion, 2),
    ("weapons/emp", emp, 1),
    ("weapons/missile", missile, 2),
    ("weapons/missile_heavy", lambda v: missile(v, heavy=True), 2),
    ("weapons/cluster", cluster, 2),
    ("impacts/hull_hit", hull_hit, 4),
    ("impacts/blast_small", explosion_small, 3),
    ("impacts/blast_medium", explosion_medium, 2),
    ("impacts/blast_large", explosion_large, 2),
]


def write(rel, x, wav_dir):
    pcm = (np.clip(x, -1, 1) * 32767).astype(np.int16)
    out = os.path.join(AUDIO, rel + ".ogg")
    os.makedirs(os.path.dirname(out), exist_ok=True)
    wav = os.path.join(wav_dir or os.path.dirname(out), os.path.basename(rel) + ".wav")
    with wave.open(wav, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(pcm.tobytes())
    subprocess.run(["oggenc", "-Q", "-q", "6", "-o", out, wav], check=True)
    if not wav_dir:
        os.remove(wav)


def main():
    wav_dir = None
    if "--wav" in sys.argv:
        wav_dir = os.path.abspath(sys.argv[sys.argv.index("--wav") + 1])
        os.makedirs(wav_dir, exist_ok=True)
    for name, make, count in SOUNDS:
        for v in range(count):
            x = make(v)
            rel = f"{name}_{v + 1}"
            write(rel, x, wav_dir)
            rms = 20 * np.log10(np.sqrt(np.mean(x ** 2)) + 1e-9)
            print(f"{rel:32s} {len(x) / SR:5.2f}s  peak {np.max(np.abs(x)):.2f}  rms {rms:6.1f} dB")


if __name__ == "__main__":
    main()
