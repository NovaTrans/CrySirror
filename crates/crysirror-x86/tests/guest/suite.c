// SPDX-License-Identifier: MPL-2.0
// Differential suite: every t_* function returns a checksum that must match
// the same source compiled for the host. Only portable C semantics are used.
typedef unsigned int u32;
typedef int i32;
typedef unsigned long long u64;
typedef long long i64;
typedef unsigned short u16;
typedef unsigned char u8;

void *memcpy(void *d, const void *s, unsigned long n) {
    u8 *a = d; const u8 *b = s;
    while (n--) *a++ = *b++;
    return d;
}
void *memset(void *d, int c, unsigned long n) {
    u8 *a = d;
    while (n--) *a++ = (u8)c;
    return d;
}

static u32 mix(u32 h, u32 v) { h ^= v; h *= 0x01000193u; return h ^ (h >> 13); }

u32 t_alu(u32 seed) {
    u32 h = 2166136261u, x = seed;
    for (int i = 0; i < 200; i++) {
        x = x * 1103515245u + 12345u;
        u32 y = x >> (i & 31), z = x << (i & 31);
        h = mix(h, x + y - z);
        h = mix(h, (x ^ 0x5a5a5a5a) & (y | 0x0f0f));
        h = mix(h, (u32)((i32)x >> (i % 32)));
        h = mix(h, (x << 7) | (x >> 25));
        h = mix(h, (u32)((i32)x < (i32)y) + (x < y) * 2 + (x == z) * 4);
    }
    return h;
}

u32 t_muldiv(u32 seed) {
    u32 h = 1, x = seed | 1;
    for (int i = 1; i < 150; i++) {
        x = x * 69069u + 1;
        i32 s = (i32)x, d = (i32)(x >> 7) | 1;
        if (i & 1) d = -d;
        h = mix(h, (u32)(s / d));
        h = mix(h, (u32)(s % d));
        h = mix(h, x / ((x >> 11) | 1));
        h = mix(h, x % (u32)(i * 37 + 1));
        u64 p = (u64)x * (u64)(x ^ 0xdeadbeef);
        h = mix(h, (u32)p); h = mix(h, (u32)(p >> 32));
        i64 q = (i64)s * (i64)d;
        h = mix(h, (u32)(q >> 32));
        u16 w = (u16)x; h = mix(h, (u32)(w / ((w >> 3) | 1)));
        u8 b = (u8)x; h = mix(h, (u32)((signed char)b / 3));
    }
    return h;
}

u32 t_u64(u32 seed) {
    u64 a = ((u64)seed << 32) | (seed ^ 0x9e3779b9u), h = 0;
    for (int i = 0; i < 100; i++) {
        a = a * 6364136223846793005ull + 1442695040888963407ull;
        h ^= a >> (i % 64);
        h += a << (i % 17);
        h ^= (u64)((i64)a >> 13);
        h = (h << 9) | (h >> 55);
    }
    return (u32)h ^ (u32)(h >> 32);
}

static int fib(int n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
static u32 sw(u32 v) {
    switch (v % 9) {
        case 0: return v * 3; case 1: return v ^ 77; case 2: return v + 1000;
        case 3: return v >> 2; case 4: return ~v; case 5: return v * v;
        case 6: return v - 9; case 7: return v | 0x100; default: return v & 0xff;
    }
}
u32 t_control(u32 seed) {
    u32 h = (u32)fib(18);
    for (u32 i = 0; i < 300; i++) h = mix(h, sw(seed + i * 7));
    return h;
}

u32 t_bits(u32 seed) {
    u32 h = 7, x = seed | 0x10;
    for (int i = 0; i < 100; i++) {
        x = x * 2654435761u + (u32)i;
        u32 nz = x | 1;
        h = mix(h, (u32)__builtin_ctz(nz));
        h = mix(h, (u32)__builtin_clz(nz));
        h = mix(h, (u32)__builtin_popcount(x));
        h = mix(h, __builtin_bswap32(x));
        h = mix(h, (x >> (i & 15)) & 1);
        u16 s = (u16)x; h = mix(h, (u32)(u16)((s << 3) | (s >> 13)));
    }
    return h;
}

u32 t_memory(u32 seed) {
    u8 buf[512]; u32 words[64];
    memset(buf, (int)(seed & 0xff), sizeof buf);
    for (int i = 0; i < 64; i++) words[i] = seed * (u32)i + 3;
    memcpy(buf + 7, words, sizeof words);
    u32 h = 0;
    for (int i = 0; i < 512; i++) h = mix(h, buf[i]);
    for (int i = 63; i > 0; i--) { u32 t = words[i]; words[i] = words[(t >> 3) % (u32)i]; words[(t >> 3) % (u32)i] = t; }
    for (int i = 0; i < 64; i++) h = mix(h, words[i]);
    return h;
}

u32 t_float(u32 seed) {
    double a = (double)(seed % 1000) + 0.5, b = 3.0, h = 0;
    float f = (float)(seed % 300) * 0.25f;
    for (int i = 0; i < 60; i++) {
        a = a * 1.5 - (double)i;
        if (a > 1.0e6 || a < -1.0e6) a = a / 1024.0;
        b = b + a / 8.0;
        f = f * 0.5f + (float)i;
        h += a - b + (double)f;
        h += (double)(i32)(a / 3.0);
        h += __builtin_sqrt((double)(i * i));
    }
    u32 r = (u32)(i32)(h / 16.0);
    r = mix(r, (u32)(i32)b);
    r = mix(r, (u32)(i32)(f * 4.0f));
    r = mix(r, (a < b) + (a == b) * 2 + (f > 10.0f) * 4);
    return r;
}

typedef struct { u32 a; u16 b; u8 c; double d; } Rec;
static void fill(Rec *r, int n, u32 s) { for (int i = 0; i < n; i++) { r[i].a = s + (u32)i; r[i].b = (u16)(s >> i); r[i].c = (u8)i; r[i].d = (double)i / 2.0; } }
u32 t_struct(u32 seed) {
    Rec r[32]; fill(r, 32, seed);
    u32 h = 0;
    for (int i = 0; i < 32; i++) { h = mix(h, r[i].a); h = mix(h, r[i].b); h = mix(h, r[i].c); h = mix(h, (u32)(i32)(r[i].d * 4.0)); }
    return h;
}
