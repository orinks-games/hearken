"""Rebuild the horizontal headphone filters with Python and NumPy.

Input: https://sound.media.mit.edu/resources/KEMAR/compact.zip
Bill Gardner and Keith Martin, MIT Media Lab, 1994. Copyright 1994 MIT
Media Laboratory. See ../src/headphones/README.md for attribution and use.
"""

from hashlib import sha256
from io import BytesIO
from pathlib import Path
import sys
import wave
from zipfile import ZipFile

import numpy as np


SOURCE_SHA256 = "0bcd69f8e8760cf8eacff4a89594ceca7d44fb94f28ecf0bf19970003bbfb3e0"
RATE = 44100
N = 1024
TAPS = 48


def response(archive, azimuth):
    data = archive.read(f"elev0/H0e{azimuth:03}a.wav")
    with wave.open(BytesIO(data)) as f:
        assert (f.getframerate(), f.getnchannels(), f.getsampwidth()) == (RATE, 2, 2)
        return np.frombuffer(f.readframes(128), dtype="<i2").reshape(128, 2) / 32768


def filters(hrir):
    # Remove the coloration common to the horizontal plane, so a voice
    # keeps its own timbre. The two axial measurements occur only once.
    measured = np.fft.rfft(hrir, N, axis=1)
    weight = np.ones(len(hrir))
    weight[[0, -1]] = 0.5
    power = np.average(abs(measured) ** 2, weights=weight, axis=0).mean(axis=1)
    relative = abs(measured) / np.sqrt(power)[None, :, None]
    # Keep narrow notches from dominating. Use a minimum-phase filter
    # at every direction so interpolating adjacent taps does not average
    # together two different arrival times.
    cep = np.fft.irfft(np.log(np.clip(relative, 0.20, 2.0)), axis=1)
    cep[:, 1 : N // 2] *= 2
    cep[:, N // 2 + 1 :] = 0
    aligned = np.exp(np.fft.rfft(cep, axis=1))
    taps = np.fft.irfft(aligned, axis=1)[:, :TAPS].copy()
    taps[:, -16:] *= np.hanning(32)[None, 16:, None]

    # Fit the remaining interaural phase difference below 1.5 kHz.
    # Positive delay means the left ear is farther away.
    freq = np.fft.rfftfreq(N, 1 / RATE)
    band = (freq >= 200) & (freq <= 1500)
    residual = measured / np.fft.rfft(taps, N, axis=1)
    phase = np.unwrap(np.angle(residual[:, :, 1] * residual[:, :, 0].conj()), axis=1)
    omega = 2 * np.pi * freq[band]
    delay = (phase[:, band] @ omega) / np.dot(omega, omega)
    assert np.all(np.abs(delay[[0, -1]]) < 0.000001)
    assert delay.min() > -0.000001 and 0.0005 < delay.max() < 0.0009
    return taps, delay


def main(path):
    assert sha256(path.read_bytes()).hexdigest() == SOURCE_SHA256
    with ZipFile(path) as archive:
        hrir = np.stack([response(archive, a) for a in range(0, 181, 5)])
    taps, delay = filters(hrir)
    assert np.max(abs(taps)) < 2
    words = np.column_stack((delay * 1e7, taps.reshape(len(delay), -1) * 16384))
    data = np.rint(words).astype("<i2").tobytes()
    root = Path(__file__).resolve().parents[1]
    (root / "src/headphones/kemar.bin").write_bytes(data)
    print(f"{len(data)} bytes, SHA-256 {sha256(data).hexdigest()}")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
