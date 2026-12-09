// SPDX-License-Identifier: MPL-2.0
// MMX reference vectors from real execution: each line is
// "name imm a b result" (hex); ".i" marks an immediate shift count. Build and
// run with gen.sh.
#include <stdint.h>
#include <stdio.h>

typedef uint64_t (*fn)(uint64_t, uint64_t);

#define RR(name)                                                                  \
  static uint64_t f_##name(uint64_t a, uint64_t b) {                              \
    uint64_t r;                                                                   \
    __asm__ volatile("movq %1, %%mm0\n\tmovq %2, %%mm1\n\t" #name " %%mm1, %%mm0\n\t" \
                     "movq %%mm0, %0\n\temms" : "=m"(r) : "m"(a), "m"(b) : "mm0", "mm1"); \
    return r;                                                                     \
  }
#define RI(name, imm)                                                             \
  static uint64_t f_##name##_##imm(uint64_t a, uint64_t b) {                      \
    uint64_t r; (void)b;                                                          \
    __asm__ volatile("movq %1, %%mm0\n\t" #name " $" #imm ", %%mm0\n\t"           \
                     "movq %%mm0, %0\n\temms" : "=m"(r) : "m"(a) : "mm0");        \
    return r;                                                                     \
  }
#define SHUF(imm)                                                                 \
  static uint64_t f_pshufw_##imm(uint64_t a, uint64_t b) {                        \
    uint64_t r; (void)a;                                                          \
    __asm__ volatile("movq %1, %%mm1\n\tpshufw $" #imm ", %%mm1, %%mm0\n\t"       \
                     "movq %%mm0, %0\n\temms" : "=m"(r) : "m"(b) : "mm0", "mm1"); \
    return r;                                                                     \
  }

#define LANE(X) X(paddb) X(paddw) X(paddd) X(paddq) X(psubb) X(psubw) X(psubd) X(psubq) \
  X(paddsb) X(paddsw) X(paddusb) X(paddusw) X(psubsb) X(psubsw) X(psubusb) X(psubusw) \
  X(pmullw) X(pmulhw) X(pmulhuw) X(pmuludq) X(pmaddwd) X(pand) X(pandn) X(por) X(pxor) \
  X(pcmpeqb) X(pcmpeqw) X(pcmpeqd) X(pcmpgtb) X(pcmpgtw) X(pcmpgtd) \
  X(packsswb) X(packssdw) X(packuswb) X(punpcklbw) X(punpcklwd) X(punpckldq) \
  X(punpckhbw) X(punpckhwd) X(punpckhdq) X(psllw) X(pslld) X(psllq) X(psrlw) X(psrld) \
  X(psrlq) X(psraw) X(psrad) X(pavgb) X(pavgw) X(pminub) X(pmaxub) X(pminsw) X(pmaxsw) X(psadbw)
LANE(RR)

#define IMMS(X, n) X(n, 0) X(n, 1) X(n, 7) X(n, 15) X(n, 16) X(n, 31) X(n, 32) X(n, 63) X(n, 64) X(n, 200)
#define RI2(n, i) RI(n, i)
#define SHIFTS(X) X(psllw) X(pslld) X(psllq) X(psrlw) X(psrld) X(psrlq) X(psraw) X(psrad)
#define DEF_SHIFT(n) IMMS(RI2, n)
SHIFTS(DEF_SHIFT)
SHUF(0x00) SHUF(0x1b) SHUF(0x4e) SHUF(0xb1) SHUF(0xe4) SHUF(0xff)

struct op { const char *name; int imm; fn f; };
#define E_RR(n) {#n, 0, f_##n},
#define E_RI(n, i) {#n ".i", i, f_##n##_##i},
#define E_SHIFT(n) IMMS(E_RI, n)
static const struct op ops[] = {
  LANE(E_RR)
  SHIFTS(E_SHIFT)
  {"pshufw", 0x00, f_pshufw_0x00}, {"pshufw", 0x1b, f_pshufw_0x1b}, {"pshufw", 0x4e, f_pshufw_0x4e},
  {"pshufw", 0xb1, f_pshufw_0xb1}, {"pshufw", 0xe4, f_pshufw_0xe4}, {"pshufw", 0xff, f_pshufw_0xff},
};

static uint64_t state = 0x9e3779b97f4a7c15u;
static uint64_t next(void) {
  state ^= state << 13; state ^= state >> 7; state ^= state << 17;
  return state;
}

int main(void) {
  static const uint64_t edge[] = {0, ~0ull, 0x8000000000000000ull, 0x7fffffffffffffffull,
    0x8080808080808080ull, 0x7f7f7f7f7f7f7f7full, 0x8000800080008000ull, 0x7fff7fff7fff7fffull,
    0x00ff00ff00ff00ffull, 1, 15, 16, 32, 64, 0x100000000ull};
  const int ne = sizeof edge / sizeof *edge;
  for (unsigned k = 0; k < sizeof ops / sizeof *ops; k++) {
    const struct op *o = &ops[k];
    for (int i = 0; i < ne; i++)
      for (int j = 0; j < ne; j++)
        if (o->imm == 0 || j == 0 || i < 4)
          printf("%s %x %016llx %016llx %016llx\n", o->name, o->imm, (unsigned long long)edge[i],
                 (unsigned long long)edge[j], (unsigned long long)o->f(edge[i], edge[j]));
    for (int i = 0; i < 32; i++) {
      uint64_t a = next(), b = next();
      if (i & 1) b &= 0x7f;  // shift counts in range
      printf("%s %x %016llx %016llx %016llx\n", o->name, o->imm, (unsigned long long)a,
             (unsigned long long)b, (unsigned long long)o->f(a, b));
    }
  }
  return 0;
}
