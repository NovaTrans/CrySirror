// SPDX-License-Identifier: MPL-2.0
// x87 reference vectors: runs real x87 instructions (x86_64; on Apple
// silicon under Rosetta 2) for each operation, control word and input pair
// and prints "op cw a b result status" with raw 80-bit values in hex.
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef struct { uint64_t m; uint16_t se; } __attribute__((packed)) f80;

static uint64_t state = 0x9e3779b97f4a7c15ull;
static uint64_t next(void) {
    uint64_t z = (state += 0x9e3779b97f4a7c15ull);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ull;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebull;
    return z ^ (z >> 31);
}

#define BIN(name, text) \
    static void name(uint16_t cw, f80 a, f80 b, f80 *r, uint16_t *sw) { \
        __asm__ volatile("fninit\n fldcw %[cw]\n fldt %[b]\n fldt %[a]\n" text "\n fstpt %[r]\n fnstsw %[sw]\n fninit" \
            : [r] "=m"(*r), [sw] "=m"(*sw) : [cw] "m"(cw), [a] "m"(a), [b] "m"(b) : "st", "st(1)", "st(2)", "memory"); }
BIN(op_add, "fadd %%st(1), %%st")
BIN(op_sub, "fsub %%st(1), %%st")
BIN(op_mul, "fmul %%st(1), %%st")
BIN(op_div, "fdiv %%st(1), %%st")
BIN(op_prem, "fprem")
BIN(op_prem1, "fprem1")
BIN(op_scale, "fscale")
BIN(op_sqrt, "fsqrt")
BIN(op_rndint, "frndint")
BIN(op_f2xm1, "f2xm1")
BIN(op_sin, "fsin")
BIN(op_cos, "fcos")
BIN(op_ptan, "fptan\n fstp %%st(0)")
BIN(op_xtract, "fxtract\n fstp %%st(0)")
BIN(op_xtract_sig, "fxtract")
/* ST1 op log2/atan with ST0 = a: results land in ST(0) after the pop. */
BIN(op_yl2x, "fyl2x")
BIN(op_yl2xp1, "fyl2xp1")
BIN(op_patan, "fpatan")
BIN(op_com, "fcom %%st(1)")
BIN(op_ucom, "fucom %%st(1)")

#define STORE(name, text, type) \
    static void name(uint16_t cw, f80 a, f80 b, f80 *r, uint16_t *sw) { \
        type v; (void)b; memset(&v, 0, sizeof v); \
        __asm__ volatile("fninit\n fldcw %[cw]\n fldt %[a]\n" text " %[v]\n fnstsw %[sw]\n fninit" \
            : [v] "=m"(v), [sw] "=m"(*sw) : [cw] "m"(cw), [a] "m"(a) : "st", "memory"); \
        memset(r, 0, sizeof *r); memcpy(r, &v, sizeof v); }
STORE(op_st32, "fstps", uint32_t)
STORE(op_st64, "fstpl", uint64_t)
STORE(op_ist16, "fistps", uint16_t)
STORE(op_ist32, "fistpl", uint32_t)
STORE(op_ist64, "fistpll", uint64_t)
STORE(op_bst, "fbstp", f80)

#define CONST(name, text) \
    static void name(uint16_t cw, f80 a, f80 b, f80 *r, uint16_t *sw) { (void)a; (void)b; \
        __asm__ volatile("fninit\n fldcw %[cw]\n" text "\n fstpt %[r]\n fnstsw %[sw]\n fninit" \
            : [r] "=m"(*r), [sw] "=m"(*sw) : [cw] "m"(cw) : "st", "memory"); }
CONST(op_ldpi, "fldpi") CONST(op_ldl2t, "fldl2t") CONST(op_ldl2e, "fldl2e") CONST(op_ldlg2, "fldlg2") CONST(op_ldln2, "fldln2")

typedef void (*Op)(uint16_t, f80, f80, f80 *, uint16_t *);
struct { const char *name; Op f; int kind; } ops[] = {
    {"add", op_add, 0}, {"sub", op_sub, 0}, {"mul", op_mul, 0}, {"div", op_div, 0}, {"sqrt", op_sqrt, 1},
    {"prem", op_prem, 0}, {"prem1", op_prem1, 0}, {"scale", op_scale, 2}, {"rndint", op_rndint, 1},
    {"st32", op_st32, 1}, {"st64", op_st64, 1}, {"ist16", op_ist16, 1}, {"ist32", op_ist32, 1},
    {"ist64", op_ist64, 1}, {"bst", op_bst, 1}, {"com", op_com, 0}, {"ucom", op_ucom, 0},
    {"xtract", op_xtract, 1}, {"xtractsig", op_xtract_sig, 1},
    {"f2xm1", op_f2xm1, 3}, {"sin", op_sin, 4}, {"cos", op_cos, 4}, {"ptan", op_ptan, 4},
    {"yl2x", op_yl2x, 5}, {"yl2xp1", op_yl2xp1, 6}, {"patan", op_patan, 0},
    {"ldpi", op_ldpi, 7}, {"ldl2t", op_ldl2t, 7}, {"ldl2e", op_ldl2e, 7}, {"ldlg2", op_ldlg2, 7}, {"ldln2", op_ldln2, 7},
};

static f80 mk(int s, int e, uint64_t m) { f80 v = {m, (uint16_t)((s ? 0x8000 : 0) | e)}; return v; }
static f80 special(int i) {
    switch (i % 24) {
        case 0: return mk(0, 0, 0); case 1: return mk(1, 0, 0);
        case 2: return mk(0, 0x7fff, 1ull << 63); case 3: return mk(1, 0x7fff, 1ull << 63);
        case 4: return mk(0, 0x7fff, 0xc000000000000000ull | (next() >> 8)); /* QNaN */
        case 5: return mk(1, 0x7fff, 0x8000000000000001ull | (next() >> 12)); /* SNaN */
        case 6: return mk(next() & 1, 0, next() >> 3); /* denormal */
        case 7: return mk(0, 0, (1ull << 63) | next() >> 20); /* pseudo-denormal */
        case 8: return mk(0, 0x3fff, next() >> 1); /* unnormal */
        case 9: return mk(0, 0x7ffe, ~0ull); case 10: return mk(1, 0x7ffe, ~0ull);
        case 11: return mk(0, 1, 1ull << 63);
        case 12: return mk(0, 0x3fff, 1ull << 63); case 13: return mk(1, 0x3fff, 1ull << 63);
        case 14: return mk(0, 0x3ffe, 1ull << 63); case 15: return mk(0, 0x4000, 0xc000000000000000ull);
        case 16: return mk(0, 0x3fff + 62, (1ull << 63) | next()); /* near 2^63 */
        case 17: return mk(0, 0x3fff + 63, 1ull << 63);
        case 18: return mk(next() & 1, 0x3fff - 70, (1ull << 63) | next());
        case 19: return mk(0, 0x3fff, (1ull << 63) | (next() >> 40)); /* close to 1 */
        case 20: return mk(0, 0x3ffe, ~0ull); /* just below 1 */
        case 21: return mk(0, 0x3ffd, 0xc90fdaa22168c235ull); /* pi/4 */
        default: return mk(next() & 1, 0x3fff + (int)(next() % 40) - 20, (1ull << 63) | next());
    }
}
static f80 rnd(int kind, f80 other, int mode) {
    uint64_t r = next();
    int s = r & 1, e;
    switch (kind) {
        case 3: e = 0x3fff - 1 - (int)(next() % 30); break;            /* |x| < 1 */
        case 4: e = 0x3fff + (int)(next() % 70) - 8; break;            /* trig incl. large */
        case 6: e = 0x3fff - 2 - (int)(next() % 40); break;            /* small for yl2xp1 */
        default:
            switch (mode % 4) {
                case 0: e = 0x3fff + (int)(next() % 128) - 64; break;
                case 1: e = (other.se & 0x7fff) + (int)(next() % 5) - 2; break; /* cancellation */
                case 2: e = (int)(next() % 0x7fff); break;
                default: e = (next() & 1) ? 1 + (int)(next() % 80) : 0x7ffe - (int)(next() % 80); break;
            }
    }
    if (kind == 5) s = 0;
    if (e < 1) e = 1; if (e > 0x7ffe) e = 0x7ffe;
    return mk(s, e, (1ull << 63) | next());
}

int main(void) {
    const uint16_t pcs[] = {0x0000, 0x0200, 0x0300};
    for (unsigned o = 0; o < sizeof ops / sizeof ops[0]; o++) {
        int kind = ops[o].kind;
        for (int p = 0; p < 3; p++) {
            /* precision control only matters for arithmetic and sqrt */
            if (p < 2 && !(o <= 4 || kind == 2)) continue;
            for (int rc = 0; rc < 4; rc++) {
                uint16_t cw = (uint16_t)(0x3f | pcs[p] | rc << 10);
                int n = kind == 7 ? 1 : 160;
                for (int i = 0; i < n; i++) {
                    f80 a, b;
                    if (i < 48 && kind != 3 && kind != 4) { a = special(i); b = special(i / 2 + 5 * i); }
                    else { a = rnd(kind, a, i); b = rnd(kind == 5 || kind == 6 ? 0 : kind, a, i + 1); }
                    if (kind == 2) { b = mk(next() & 1, 0x3fff + (int)(next() % 16), (1ull << 63) | next()); }
                    if (kind == 5) { f80 t = a; a = b; b = t; } /* yl2x: ST0 = x > 0 */
                    f80 r; uint16_t sw;
                    ops[o].f(cw, a, b, &r, &sw);
                    printf("%s %04x %04x%016llx %04x%016llx %04x%016llx %04x\n", ops[o].name, cw, a.se,
                           (unsigned long long)a.m, b.se, (unsigned long long)b.m, r.se, (unsigned long long)r.m, sw);
                }
            }
        }
    }
    return 0;
}
