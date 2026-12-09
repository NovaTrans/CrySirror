#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Correctly rounded transcendental results for the finite in-domain inputs
of vectors.txt, at ~265-bit working precision (decimal, 80 digits). FSIN,
FCOS and FPTAN reduce by the x87's 66-bit pi. Output: op cw a b result c1."""
import sys
from decimal import Decimal as D, getcontext
from fractions import Fraction as F
from pathlib import Path

getcontext().prec = 80
TINY = D(10) ** -78
PI66 = F(0x3243F6A8885A308D3, 2 ** 64)
PI = D("3.141592653589793238462643383279502884197169399375105820974944592307816406286208998628034825342117068")


def f80(h):
    se, m = int(h[:4], 16), int(h[4:], 16)
    e = se & 0x7FFF
    return (-1 if se >> 15 else 1) * F(m) * F(2) ** (max(e, 1) - 16383 - 63)


def dec(v):
    return D(v.numerator) / D(v.denominator)


def frac(v):
    return F(v)


def round80(v, rc):
    """(hex, c1) of v rounded to 64 bits by RC (0 even, 1 down, 2 up, 3 zero),
    with extended-range overflow and denormal results."""
    if v == 0:
        return "%04x%016x" % (0, 0), 0
    s = v < 0
    a = abs(v)
    e = a.numerator.bit_length() - a.denominator.bit_length()
    while F(2) ** e > a:
        e -= 1
    while F(2) ** (e + 1) <= a:
        e += 1
    e = max(e, -16382)  # denormals keep the minimum exponent
    m = a / F(2) ** (e - 63)
    mi = int(m)
    fr = m - mi
    up = {0: fr > F(1, 2) or (fr == F(1, 2) and mi & 1), 1: s and fr > 0, 2: (not s) and fr > 0, 3: False}[rc]
    mi += up
    if mi >> 64:
        mi >>= 1
        e += 1
    sign = 0x8000 if s else 0
    if e + 16383 >= 0x7FFF:
        to_inf = rc == 0 or rc == 1 and s or rc == 2 and not s
        return ("%04x%016x" % (sign | 0x7FFF, 1 << 63) if to_inf else "%04x%016x" % (sign | 0x7FFE, (1 << 64) - 1)), int(to_inf)
    field = e + 16383 if mi >> 63 else 0
    return "%04x%016x" % (sign | field, mi), int(bool(up))


def log1p(x):
    # 2 atanh(x / (2 + x)) keeps the relative precision of tiny x.
    z = x / (2 + x)
    t, s, n = z, z, 1
    while abs(t) > abs(s) * TINY:
        t = t * z * z
        s += t / (2 * n + 1)
        n += 1
    return 2 * s


def sin_cos(x):
    t, s, n = x, x, 1
    while abs(t) > TINY:
        t = -t * x * x / ((2 * n) * (2 * n + 1))
        s += t
        n += 1
    t, c, n = D(1), D(1), 1
    while abs(t) > TINY:
        t = -t * x * x / ((2 * n - 1) * (2 * n))
        c += t
        n += 1
    return s, c


def atan(z):
    # z >= 0: halve the angle until small, then the Taylor series.
    k = 0
    while z > D("0.1"):
        z = z / (1 + (1 + z * z).sqrt())
        k += 1
    t, s, n = z, z, 1
    while abs(t) > TINY:
        t = -t * z * z
        s += t / (2 * n + 1)
        n += 1
    return s * 2 ** k


def compute(op, a, b):
    x, y = f80(a), f80(b)
    if op in ("sin", "cos", "ptan"):
        q = round(x / (PI66 / 2))
        r = dec(x - q * (PI66 / 2))
        s, c = sin_cos(r)
        s, c = [(s, c), (c, -s), (-s, -c), (-c, s)][q % 4]
        return {"sin": s, "cos": c, "ptan": s / c}[op]
    if op == "f2xm1":
        return (dec(x) * D(2).ln()).exp() - 1
    if op == "yl2x":
        return (dec(x).ln() / D(2).ln()) * dec(y)
    if op == "yl2xp1":
        return (log1p(dec(x)) / D(2).ln()) * dec(y)
    if op == "patan":
        # ST0 = a = x, ST1 = b = y: atan(y / x) in the quadrant of (x, y).
        ax, ay = abs(dec(x)), abs(dec(y))
        t = atan(ay / ax) if ay <= ax else PI / 2 - atan(ax / ay)
        if x < 0:
            t = PI - t
        return -t if y < 0 else t
    raise ValueError(op)


def finite_normal(h):
    se, m = int(h[:4], 16), int(h[4:], 16)
    e = se & 0x7FFF
    return 0 < e < 0x7FFF and m >> 63


def main():
    here = Path(__file__).parent
    out = []
    for line in (here / "vectors.txt").read_text().splitlines():
        f = line.split()
        op = f[0]
        if op not in ("sin", "cos", "ptan", "f2xm1", "yl2x", "yl2xp1", "patan"):
            continue
        a, b = f[2], f[3]
        if not finite_normal(a) or op in ("yl2x", "yl2xp1", "patan") and not finite_normal(b):
            continue
        x = f80(a)
        if op in ("sin", "cos", "ptan") and abs(x) >= 2 ** 63:
            continue
        if op == "f2xm1" and abs(x) > 1 or op == "yl2xp1" and abs(x) >= 1 - F(1) / F(D(2).sqrt()) or op == "yl2x" and x <= 0:
            continue
        # FPATAN with a quotient in the denormal range returns y/x itself
        # (checked against vectors.txt), not a rounded arctangent.
        if op == "patan" and abs(f80(b) / x) < F(2) ** -16382:
            continue
        v = compute(op, a, b)
        hexv, c1 = round80(frac(v), int(f[1], 16) >> 10 & 3)
        out.append(f"{op} {f[1]} {a} {b} {hexv} {c1}")
    (here / "exact.txt").write_text("\n".join(out) + "\n")
    print(len(out), "exact results", file=sys.stderr)


main()
