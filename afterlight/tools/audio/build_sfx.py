#!/usr/bin/env python3
"""Build the game's combat sounds.

    python3 tools/audio/build_sfx.py            # writes assets/audio/{weapons,impacts}/*.ogg
    python3 tools/audio/build_sfx.py --wav DIR  # also keeps .wav copies there (macOS can't play ogg)

Every weapon gets its own voice, made here from first principles (tuned
thumps, shaped noise, struck-metal partials, sweeps) and, where a blast wants
real air in it, layered over the recordings already in assets/audio (see
CREDITS.md). The guns and blasts stand on real ones, in tools/audio/recordings:
a synthesized thump alone sounds like a toy. The same seed gives the same files.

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
FIELD = os.path.join(ROOT, "tools", "audio", "recordings")  # real guns, CC0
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


def field(name, start, seconds, rate=1.0):
    """A stretch of a real gun going off. Under 1.0 `rate` slows it: bigger."""
    x = recording(os.path.join(FIELD, name + ".mp3"))[int(start * SR):]
    x = np.interp(np.arange(0, len(x) - 1, rate), np.arange(len(x)), x)[: int(seconds * SR)]
    n = min(int(0.25 * SR), len(x) // 3)
    x[-n:] *= np.linspace(1, 0, n)
    return x / (np.max(np.abs(x)) + 1e-9)


def weight(freq, tau, seconds=None):
    """The part you feel. Barely falls in pitch (a tone that dives is a toy
    drum), and is half noise, so it's pressure and not a note."""
    seconds = seconds or tau * 5
    t = t_of(seconds)
    f = freq * (0.85 + 0.45 * np.exp(-t / 0.03))
    tone = np.sin(2 * np.pi * np.cumsum(f) / SR)
    air = band(noise(seconds), freq * 0.5, freq * 1.7, 3.0)
    air /= np.max(np.abs(air))
    return (tone + 0.8 * air) * decay(seconds, tau, 0.003)


# ---------------------------------------------------------------- weapons

# name: (rate of the recordings, Hz of the weight, its tail, length)
BORES = {
    "small": (1.25, 74, 0.05, 0.42),  # 40 mm
    "light": (0.92, 56, 0.17, 1.3),  # 60 mm
    "medium": (0.74, 45, 0.30, 2.2),  # 170 mm
    "big": (0.55, 35, 0.52, 3.6),  # 340 mm
}
LOADS = ["ap", "he", "frag", "heat", "emp", "fire"]


def gun(bore, load, v):
    """A built gun: its bore sets how big, its shell sets what kind of bang."""
    rate, hz, tau, secs = BORES[bore]
    rate *= 1 - 0.05 * v
    if load == "he":  # more powder and a fat slow shell
        rate, hz, tau = rate * 0.88, hz * 0.9, tau * 1.25
    if load in ("ap", "heat"):
        tau *= 0.85
    t = t_of(secs)
    boom = field("deep_boom_cannon", 0.0, secs, rate)
    tank = field("tank_shots", 8.5 if v % 2 else 3.45, secs, rate) * np.exp(-t / (secs * 0.4))
    real = field("cannon", 0.1, secs, rate) * np.exp(-t / (secs * 0.5))
    crack = band(noise(0.1), 500, 4500) * decay(0.1, 0.014 / rate)
    k = {"ap": 0.8, "he": 0.25, "frag": 0.45, "heat": 0.6, "emp": 0.35, "fire": 0.3}[load]
    bang = [(weight(hz, tau, min(secs, tau * 6)), 1.0, 0), (boom, 0.8, 0), (tank, 0.55, 0), (real, 0.6, 0), (crack, k, 0)]
    layers = []
    long = np.exp(-t / (tau * 2.2))
    if load == "ap":  # the shell's own shock wave, right behind the bang
        whip = band(noise(0.05), 1500, 7000) * decay(0.05, 0.005)
        layers += [(whip, 1.0, 0.004), (whip, 0.7, 0.022 / rate)]
    elif load == "he":
        layers += [(weight(hz * 0.8, tau * 1.2, min(secs, tau * 6)), 0.6, 0.05 / rate)]
    elif load == "frag":  # the case tearing up
        layers += [(crackle(secs, 420, 350, 3000) * np.minimum(t / 0.02, 1) * long, 1.6, 0.012)]
    elif load == "heat":  # a jet: air screaming through a small hole
        hiss = closing(band(noise(secs), 500, None), 5500, 500, tau * 0.7) * np.minimum(t / 0.01, 1) * long
        layers += [(hiss, 1.1, 0.008)]
    elif load == "emp":
        arcs = crackle(secs, 1500, 700, 5000) * long
        growl = np.sign(np.sin(2 * np.pi * hz * 1.7 * t)) * (0.5 + 0.5 * np.sin(2 * np.pi * 27 * t)) * long
        layers += [(arcs, 1.5, 0.01), (band(growl, 60, 900), 0.6, 0.01)]
    elif load == "fire":  # burning as it leaves
        flame = band(noise(secs), 110, 1300) * (1 + 0.5 * band(noise(secs), None, 14) * 12) * np.minimum(t / 0.06, 1) * np.exp(-t / (tau * 3))
        layers += [(flame / np.max(np.abs(flame)), 1.0, 0.02)]
    shape = np.exp(-t / (tau * (2.6 if load in ("he", "fire") else 1.9)))
    x = carry(mix(*bang), 0.8, 0.55)
    x[: len(shape)] *= shape[: len(x)]
    x = x / np.max(np.abs(x))
    if layers:
        x = mix((x, 1.0, 0), (mix(*layers), 0.5, 0))
    x = band(x, 24, 6500, 1.5)
    if bore != "small":
        x = room(x, 0.8 + secs * 0.5, 0.13, 50, 2200)
    # the bang fills the top; everything after it falls away
    return finish(x, 1.7, secs * 0.15)


def cannon(v):
    """The one-piece cannon module: a medium gun firing solid shot."""
    return gun("medium", "ap", v)


def railgun(v):
    """A slug past the speed of sound: a snap, a whip-crack, the rails ringing."""
    snap = band(noise(0.02), 3000, None) * decay(0.02, 0.0025)
    zap = sweep(0.11, 7200 - 500 * v, 700, 6.0) * decay(0.11, 0.03)
    ring = struck(0.5, [(2130, 1.0), (3410, 0.7), (5190, 0.5), (7650, 0.3)], 0.12, 0.02)
    punch = sweep(0.16, 150, 52) * decay(0.16, 0.045)
    hiss = band(noise(0.35), 5000, None) * decay(0.35, 0.09)
    boom = field("deep_boom_cannon", 0.0, 1.4, 0.95)
    return finish(room(carry(mix((snap, 0.8, 0), (zap, 0.35, 0.001), (ring, 0.1, 0.004), (punch, 0.4, 0), (hiss, 0.12, 0.01), (weight(46, 0.2), 1.0, 0), (boom, 0.7, 0)), 0.8, 0.5), 1.2, 0.2, 60, 5000), 1.6, 0.2)


def coilgun(v):
    """Magnets, not powder: a tight thunk and the coils letting go."""
    thunk = sweep(0.22, 230 - 14 * v, 74) * decay(0.22, 0.05)
    t = t_of(0.26)
    f = 96 + 150 * np.exp(-t / 0.05)
    phase = 2 * np.pi * np.cumsum(f) / SR
    whum = (np.sin(phase) + 0.5 * np.sin(2 * phase) + 0.33 * np.sin(3 * phase)) * decay(0.26, 0.07, 0.004)
    tick = band(noise(0.03), 2200, 8000) * decay(0.03, 0.005)
    return finish(room(carry(mix((thunk, 0.5, 0), (band(whum, None, 900), 0.5, 0), (tick, 0.25, 0), (weight(54, 0.13), 1.0, 0)), 0.8, 0.5), 0.9, 0.16, 60, 3000), 1.6, 0.1)


def gatling(v):
    return gun("small", "ap", v)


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
    return finish(room(mix((whoosh, 0.9, 0), (bloom, 0.9, 0), (fizz, 0.3, 0.01), (band(wobble, None, 1200), 0.3, 0), (weight(48, 0.2), 1.1, 0)), 1.0, 0.2, 60, 3000), 1.5, 0.1)


def ion(v):
    """A discharge: arcing, and the mains-hum of it underneath."""
    secs = 0.5
    t = t_of(secs)
    arcs = crackle(secs, 2600, 1500, 9000) * np.exp(-t / 0.13)
    buzz = np.sign(np.sin(2 * np.pi * (118 + 8 * v) * t)) * (0.5 + 0.5 * np.sign(np.sin(2 * np.pi * 37 * t)))
    buzz = band(buzz, 100, 2600) * decay(secs, 0.11, 0.002)
    snap = band(noise(0.025), 2500, None) * decay(0.025, 0.004)
    drop = sweep(0.2, 2600, 300, 5.0) * decay(0.2, 0.05)
    return finish(room(mix((arcs, 0.9, 0), (buzz, 0.55, 0), (snap, 0.5, 0), (drop, 0.12, 0), (weight(60, 0.12), 1.0, 0)), 0.8, 0.15, 60, 5000), 2.0, 0.1)


def emp(_):
    """A pulse: the air going out of the room, then everything electrical complaining."""
    secs = 1.2
    t = t_of(secs)
    drop = sweep(secs, 210, 27, 3.5) * decay(secs, 0.3, 0.01)
    ringmod = np.sin(2 * np.pi * 740 * t) * np.sin(2 * np.pi * 93 * t) * decay(secs, 0.2, 0.01)
    whine = sweep(0.5, 900, 5200, 2.0) * np.minimum(t_of(0.5) / 0.3, 1.0) ** 2 * np.minimum((0.5 - t_of(0.5)) / 0.01, 1.0)
    arcs = crackle(secs, 700, 2000, 8000) * np.exp(-t / 0.4)
    return finish(room(mix((drop, 1.0, 0), (ringmod, 0.2, 0), (whine, 0.06, 0), (arcs, 0.3, 0.45), (weight(36, 0.5), 1.0, 0)), 1.6, 0.25, 40, 3000), 1.6, 0.3)


def missile(v, heavy=False):
    """A motor lighting and going away from you."""
    secs = 1.5 if heavy else 1.0
    t = t_of(secs)
    pop = sweep(0.12, 170 if heavy else 230, 60) * decay(0.12, 0.03)
    hiss = closing(band(noise(secs), 250 if heavy else 400, None), 5200 - 300 * v, 500, secs * 0.45)
    hiss *= np.minimum(t / 0.03, 1.0) * np.exp(-t / (secs * 0.36))
    rumble = band(noise(secs), 45, 240 if heavy else 320) * np.minimum(t / 0.05, 1.0) * np.exp(-t / (secs * 0.3))
    flutter = 1.0 + 0.18 * np.sin(2 * np.pi * (23 + 4 * v) * t)
    kick = weight(40 if heavy else 54, 0.3 if heavy else 0.17)
    rumble /= np.max(np.abs(rumble))
    hiss = band(hiss, None, 2600)
    return finish(room(carry(mix((pop, 0.3, 0), (kick, 1.0, 0), (hiss * flutter, 0.6, 0.01), (rumble * flutter, 1.0, 0.02)), 0.85, 0.5), 1.2, 0.2, 50, 2500), 1.6, 0.3)


def cluster(v):
    """Small rockets ripple-fired."""
    one = [missile(v + k)[: int(0.45 * SR)] * decay(0.45, 0.14, 0.002) for k in range(3)]
    return finish(mix((one[0], 1.0, 0), (one[1], 0.85, 0.07 + 0.01 * v), (one[2], 0.8, 0.15 + 0.01 * v)), 1.3, 0.1)


# ---------------------------------------------------------------- impacts

def hull_hit(v):
    """A small round into thick plate, heard from inside: a dull knock. No
    ring to it; a plate that rings is a tin."""
    knock = field("deep_boom_cannon", 0.0, 0.5, 1.5 - 0.08 * v) * decay(0.5, 0.11)
    plate = struck(0.3, [(118 + 14 * v, 1.0), (203, 0.6), (331, 0.3)], 0.06, 0.05)
    grit = band(noise(0.05), 300, 2200) * decay(0.05, 0.01)
    return finish(room(carry(mix((weight(64 - 3 * v, 0.07), 1.0, 0), (knock, 0.6, 0), (plate, 0.35, 0.001), (grit, 0.35, 0)), 0.85, 0.5), 0.8, 0.2, 50, 1500), 1.6, 0.1)


def hull_hit_heavy(v):
    """A big one: the whole ship takes it, and the frame groans after."""
    slam = field("deep_boom_cannon", 0.0, 1.6, 0.8 - 0.05 * v)
    crunch = field("tank_explosion", 0.0, 1.2, 0.6) * decay(1.2, 0.12)
    frame = struck(1.2, [(58 + 5 * v, 1.0), (97, 0.7), (161, 0.4)], 0.35, 0.04) * np.minimum(t_of(1.2) / 0.05, 1)
    return finish(room(carry(mix((weight(40, 0.28), 1.0, 0), (slam, 0.9, 0), (crunch, 0.5, 0), (frame, 0.3, 0.03)), 0.85, 0.5), 1.5, 0.22, 40, 1500), 1.8, 0.3)


def blast(seconds, hz, tau, rate, top, grit_rate, real=None, real_gain=0.0):
    t = t_of(seconds)
    boom = field("large_cannon", 0.0, seconds, rate)
    burst = field("tank_explosion", 0.0, seconds, rate) * np.exp(-t / (seconds * 0.3))
    deep = field("deep_boom_cannon", 0.0, seconds, rate)
    body = closing(band(noise(seconds), 40, None), top, 110, tau * 0.5) * decay(seconds, tau, 0.003)
    grit = crackle(seconds, grit_rate, 400, 3000) * np.minimum(t / 0.08, 1.0) * np.exp(-t / (seconds * 0.3))
    layers = [(weight(hz, tau, seconds), 1.0, 0), (deep, 0.8, 0), (boom, 0.6, 0), (burst, 0.6, 0), (body, 0.6, 0.002), (grit, 0.3, 0.05)]
    if real is not None:
        layers.append((real, real_gain, 0))
    return band(carry(mix(*layers), 0.85, 0.5), 22, 6000, 1.5)


def explosion_small(v):
    """A block or a module going."""
    real = recording(f"impacts/explosion_{1 + v % 2}.ogg", 0.8)
    return finish(room(blast(1.1, 56 - 4 * v, 0.2, 0.95, 3500, 500, real, 0.3), 1.2, 0.2, 50, 2500), 1.8, 0.2)


def explosion_medium(v):
    """A magazine or a reactor: the same, with a floor to it."""
    real = recording("impacts/explosion_deep.mp3", 1.6)
    return finish(room(blast(2.4, 42 - 3 * v, 0.45, 0.7, 3000, 700, real, 0.6), 1.8, 0.24, 40, 2200), 1.9, 0.4)


def explosion_large(v):
    """A ship: a long blast, then what's left of it coming apart."""
    real = recording("impacts/explosion_large.mp3", 3.2)
    first = blast(4.2, 32 - 2 * v, 0.9, 0.5, 2600, 900, real, 0.7)
    second = blast(2.0, 44, 0.4, 0.7, 2600, 600) * 0.8
    groan = band(noise(2.4), 50, 260) * decay(2.4, 0.9, 0.3)
    return finish(room(mix((first, 1.0, 0), (second, 0.5, 0.42 + 0.1 * v), (carry(groan), 0.35, 0.5)), 2.6, 0.28, 35, 2000), 2.0, 0.8)


# ---------------------------------------------------------------- the ship

def loop(x, seconds):
    """Fold the end back over the start, so it runs on with no seam."""
    n, lap = int(seconds * SR), len(x) - int(seconds * SR)
    fade = np.sin(np.linspace(0, np.pi / 2, lap))
    out = x[:n].copy()
    out[:lap] = x[:lap] * fade + x[n : n + lap] * fade[::-1]
    return out


def engine(_):
    """The drive, felt through the hull: pressure and slow turbulence, no note
    in it to get tired of."""
    secs = 13.5
    t = t_of(secs)
    low = band(noise(secs), 28, 85, 3.0)
    mid = band(noise(secs), 90, 260, 2.0)
    air = band(noise(secs), 400, 1400, 1.5)
    slow = band(noise(secs), None, 1.6, 2.0)
    slow = 1 + 0.35 * slow / np.max(np.abs(slow))
    norm = lambda x: x / np.sqrt(np.mean(x ** 2))
    x = (norm(low) + 0.4 * norm(mid) + 0.07 * norm(air)) * slow
    x = loop(np.tanh(x * 0.55), 12.0)
    return x / np.max(np.abs(x)) * 0.85


def warp(v):
    """The drive letting go: the slam, then space closing behind you. It fires
    as the ship jumps, so nothing leads up to it."""
    slam = blast(3.2, 30 - 2 * v, 0.7, 0.5, 1800, 60)
    slam /= np.max(np.abs(slam))
    t = t_of(3.4)
    wake = closing(band(noise(3.4), 50, None), 1500, 90, 0.8) * np.exp(-t / 1.0)
    wake /= np.max(np.abs(wake))
    hum = np.sin(2 * np.pi * np.cumsum(34 + 40 * np.exp(-t / 0.5)) / SR) * np.exp(-t / 0.9)
    return finish(room(mix((slam, 1.0, 0), (wake, 0.5, 0.03), (hum, 0.5, 0)), 2.6, 0.25, 35, 1800), 1.8, 0.8)


def launch(_):
    """Clamps off and the drive catching."""
    clamp = clunk(0)
    surge = band(noise(3.0), 32, 300) * np.minimum(t_of(3.0) / 0.5, 1) * np.exp(-t_of(3.0) / 1.1)
    surge /= np.max(np.abs(surge))
    return finish(room(mix((clamp, 0.7, 0), (surge, 0.9, 0.25), (weight(36, 0.6), 0.7, 0.3)), 1.6, 0.2, 40, 1500), 1.7, 0.6)


def clunk(v):
    """Something massive seating against something massive."""
    slab = field("deep_boom_cannon", 0.0, 0.7, 1.05 - 0.1 * v) * decay(0.7, 0.14)
    plate = struck(0.5, [(74, 1.0), (127, 0.6), (211, 0.35), (347, 0.15)], 0.12, 0.03)
    seat = band(noise(0.08), 200, 1500) * decay(0.08, 0.015)
    return finish(room(mix((weight(48, 0.12), 0.9, 0), (slab, 0.6, 0), (plate, 0.4, 0), (seat, 0.3, 0), (seat, 0.18, 0.13)), 1.1, 0.25, 50, 1400), 1.6, 0.2)


def alarm(_):
    """A klaxon two decks away, not in your ear."""
    secs = 2.4
    t = t_of(secs)
    on = np.clip(np.sin(2 * np.pi * t / 1.2) * 6, 0, 1)
    f = 196 + 26 * np.clip((t % 1.2) / 0.12, 0, 1)
    ph = 2 * np.pi * np.cumsum(f) / SR
    horn = sum(np.sin(k * ph) / k for k in (1, 2, 3, 4, 5)) * on
    wet = room(band(horn, 120, 1300), 0.6, 0.35, 120, 1500)
    out = wet[: len(t)].copy()
    out[: len(wet) - len(t)] += wet[len(t):]  # its echo runs on into the next pass
    return out / np.max(np.abs(out)) * 0.8


def key(v):
    """A switch on a console: a small dull click."""
    tap = band(noise(0.03), 500, 2600) * decay(0.03, 0.004)
    body = np.sin(2 * np.pi * (170 + 20 * v) * t_of(0.06)) * decay(0.06, 0.014)
    return finish(mix((tap, 0.5, 0), (body, 0.9, 0), (tap, 0.2, 0.028)), 1.2, 0.01, 0.7)


def tone(notes, gap, tau, dirt=0.0):
    """A console's voice: low, round, soon over."""
    layers = []
    for i, f in enumerate(notes):
        t = t_of(tau * 5)
        n = (np.sin(2 * np.pi * f * t) + 0.3 * np.sin(4 * np.pi * f * t) + dirt * np.sin(6 * np.pi * f * t)) * decay(tau * 5, tau, 0.006)
        layers.append((n, 1.0, i * gap))
    return finish(room(band(mix(*layers), 90, 1800), 0.5, 0.18, 150, 1500), 1.1, 0.05, 0.7)


# ---------------------------------------------------------------- build

SOUNDS = [
    ("weapons/cannon", cannon, 3),
    *[(f"weapons/gun_{b}_{l}", lambda v, b=b, l=l: gun(b, l, v), 2) for b in BORES for l in LOADS],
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
    ("ship/engine_loop", engine, 1),
    ("ship/warp", warp, 2),
    ("ship/launch", launch, 1),
    ("ship/clunk", clunk, 2),
    ("ship/alarm_loop", alarm, 1),
    ("interface/key", key, 3),
    ("interface/info", lambda v: tone([330], 0, 0.07), 1),
    ("interface/good", lambda v: tone([294, 392], 0.09, 0.08), 1),
    ("interface/warning", lambda v: tone([247, 247], 0.13, 0.06, 0.25), 1),
    ("interface/danger", lambda v: tone([185, 156], 0.14, 0.1, 0.4), 1),
    ("impacts/hull_hit", hull_hit, 4),
    ("impacts/hull_hit_heavy", hull_hit_heavy, 3),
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
