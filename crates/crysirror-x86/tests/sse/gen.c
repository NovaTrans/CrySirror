// SPDX-License-Identifier: MPL-2.0
// SSE scalar floating-point reference vectors from real execution: each line
// is "name mxcsr a b result mxcsr_after" (hex; all exceptions masked, flags
// cleared before each instruction). Build and run with gen.sh.
#include <stdint.h>
#include <stdio.h>

typedef uint64_t (*fn)(uint64_t, uint64_t, uint32_t *);

#define OP(name, ins, mov) OP2(name, ins, mov, mov)
#define OP2(name, ins, mov, out)                                                  \
  static uint64_t f_##name(uint64_t a, uint64_t b, uint32_t *m) {                 \
    uint64_t r = 0;                                                               \
    __asm__ volatile("ldmxcsr %3\n\t" mov " %1, %%xmm0\n\t" mov " %2, %%xmm1\n\t" \
                     ins "\n\t" out " %%xmm0, %0\n\tstmxcsr %3"                    \
                     : "=m"(r) : "m"(a), "m"(b), "m"(*m) : "xmm0", "xmm1", "memory"); \
    return r;                                                                     \
  }
// results in a general register (conversions to int, compare flags)
#define OPI(name, ins, mov)                                                       \
  static uint64_t f_##name(uint64_t a, uint64_t b, uint32_t *m) {                 \
    uint64_t r = 0; (void)b;                                                      \
    __asm__ volatile("ldmxcsr %2\n\t" mov " %1, %%xmm0\n\t" ins "\n\t"            \
                     "stmxcsr %2" : "=a"(r) : "m"(a), "m"(*m) : "xmm0", "memory"); \
    return r & 0xffffffffu;                                                       \
  }
#define OPF(name, ins, mov)                                                       \
  static uint64_t f_##name(uint64_t a, uint64_t b, uint32_t *m) {                 \
    uint64_t r = 0;                                                               \
    __asm__ volatile("ldmxcsr %3\n\t" mov " %1, %%xmm0\n\t" mov " %2, %%xmm1\n\t" \
                     ins "\n\tpushfq\n\tpopq %0\n\tstmxcsr %3"                      \
                     : "=r"(r) : "m"(a), "m"(b), "m"(*m) : "xmm0", "xmm1", "memory", "cc"); \
    return r & 0x8d5;                                                             \
  }

OP(addss, "addss %%xmm1, %%xmm0", "movd") OP(subss, "subss %%xmm1, %%xmm0", "movd")
OP(mulss, "mulss %%xmm1, %%xmm0", "movd") OP(divss, "divss %%xmm1, %%xmm0", "movd")
OP(sqrtss, "sqrtss %%xmm1, %%xmm0", "movd") OP(minss, "minss %%xmm1, %%xmm0", "movd")
OP(maxss, "maxss %%xmm1, %%xmm0", "movd")
OP(addsd, "addsd %%xmm1, %%xmm0", "movq") OP(subsd, "subsd %%xmm1, %%xmm0", "movq")
OP(mulsd, "mulsd %%xmm1, %%xmm0", "movq") OP(divsd, "divsd %%xmm1, %%xmm0", "movq")
OP(sqrtsd, "sqrtsd %%xmm1, %%xmm0", "movq") OP(minsd, "minsd %%xmm1, %%xmm0", "movq")
OP(maxsd, "maxsd %%xmm1, %%xmm0", "movq")
OP2(cvtss2sd, "cvtss2sd %%xmm1, %%xmm0", "movd", "movq") OP2(cvtsd2ss, "cvtsd2ss %%xmm1, %%xmm0", "movq", "movd")
OP(cmpltss, "cmpltss %%xmm1, %%xmm0", "movd") OP(cmpeqss, "cmpeqss %%xmm1, %%xmm0", "movd")
OP(cmpunordsd, "cmpunordsd %%xmm1, %%xmm0", "movq") OP(cmplesd, "cmplesd %%xmm1, %%xmm0", "movq")
OPI(cvtss2si, "cvtss2si %%xmm0, %%eax", "movd") OPI(cvttss2si, "cvttss2si %%xmm0, %%eax", "movd")
OPI(cvtsd2si, "cvtsd2si %%xmm0, %%eax", "movq") OPI(cvttsd2si, "cvttsd2si %%xmm0, %%eax", "movq")
OPF(comiss, "comiss %%xmm1, %%xmm0", "movd") OPF(ucomiss, "ucomiss %%xmm1, %%xmm0", "movd")
OPF(comisd, "comisd %%xmm1, %%xmm0", "movq") OPF(ucomisd, "ucomisd %%xmm1, %%xmm0", "movq")

static uint64_t f_cvtsi2ss(uint64_t a, uint64_t b, uint32_t *m) {
  uint64_t r = 0; uint32_t v = (uint32_t)a; (void)b;
  __asm__ volatile("ldmxcsr %2\n\tcvtsi2ssl %1, %%xmm0\n\tmovd %%xmm0, %0\n\tstmxcsr %2"
                   : "=m"(r) : "m"(v), "m"(*m) : "xmm0", "memory");
  return r & 0xffffffffu;
}
static uint64_t f_cvtsi2sd(uint64_t a, uint64_t b, uint32_t *m) {
  uint64_t r = 0; uint32_t v = (uint32_t)a; (void)b;
  __asm__ volatile("ldmxcsr %2\n\tcvtsi2sdl %1, %%xmm0\n\tmovq %%xmm0, %0\n\tstmxcsr %2"
                   : "=m"(r) : "m"(v), "m"(*m) : "xmm0", "memory");
  return r;
}

struct op { const char *name; int dbl; fn f; };
static const struct op ops[] = {
  {"addss", 0, f_addss}, {"subss", 0, f_subss}, {"mulss", 0, f_mulss}, {"divss", 0, f_divss},
  {"sqrtss", 0, f_sqrtss}, {"minss", 0, f_minss}, {"maxss", 0, f_maxss},
  {"addsd", 1, f_addsd}, {"subsd", 1, f_subsd}, {"mulsd", 1, f_mulsd}, {"divsd", 1, f_divsd},
  {"sqrtsd", 1, f_sqrtsd}, {"minsd", 1, f_minsd}, {"maxsd", 1, f_maxsd},
  {"cvtss2sd", 0, f_cvtss2sd}, {"cvtsd2ss", 1, f_cvtsd2ss},
  {"cmpltss", 0, f_cmpltss}, {"cmpeqss", 0, f_cmpeqss}, {"cmpunordsd", 1, f_cmpunordsd}, {"cmplesd", 1, f_cmplesd},
  {"cvtss2si", 0, f_cvtss2si}, {"cvttss2si", 0, f_cvttss2si}, {"cvtsd2si", 1, f_cvtsd2si}, {"cvttsd2si", 1, f_cvttsd2si},
  {"comiss", 0, f_comiss}, {"ucomiss", 0, f_ucomiss}, {"comisd", 1, f_comisd}, {"ucomisd", 1, f_ucomisd},
  {"cvtsi2ss", 2, f_cvtsi2ss}, {"cvtsi2sd", 2, f_cvtsi2sd},
};

static const uint64_t edge_s[] = {0, 0x80000000, 0x3f800000, 0xbf800000, 0x7f800000, 0xff800000,
  0x7fc00000, 0xffc00000, 0x7fa00001, 0x00000001, 0x807fffff, 0x00800000, 0x7f7fffff, 0x3eaaaaab,
  0x4effffff, 0xcf000000, 0x3f000000, 0x40400000};
static const uint64_t edge_d[] = {0, 0x8000000000000000, 0x3ff0000000000000, 0xbff0000000000000,
  0x7ff0000000000000, 0xfff0000000000000, 0x7ff8000000000000, 0xfff8000000000000, 0x7ff4000000000001,
  0x0000000000000001, 0x800fffffffffffff, 0x0010000000000000, 0x7fefffffffffffff, 0x3fd5555555555555,
  0x41dfffffffc00000, 0xc1e0000000000000, 0x36a0000000000000, 0x47efffffe0000000, 0x3810000000000000};
static const uint64_t edge_i[] = {0, 1, 0xffffffff, 0x7fffffff, 0x80000000, 0x01000001, 0xfeffffff, 16777217};

static uint64_t state = 0x2545f4914f6cdd1du;
static uint64_t next(void) { state ^= state << 13; state ^= state >> 7; state ^= state << 17; return state; }
static uint64_t rnd(int dbl) {
  uint64_t v = next();
  if (dbl == 1) {
    // random sign/exponent in a narrow band so results stay in range
    uint64_t e = (0x3ff - 40 + (next() % 80)) & 0x7ff;
    return (v & 0x800fffffffffffffu) | e << 52;
  }
  if (dbl == 2) return v & 0xffffffffu;
  uint64_t e = (127 - 20 + (next() % 40)) & 0xff;
  return (v & 0x807fffffu) | e << 23;
}

int main(void) {
  static const uint32_t modes[] = {0x1f80, 0x3f80, 0x5f80, 0x7f80, 0x1fc0, 0x9f80, 0x9fc0, 0xbf80};
  for (unsigned k = 0; k < sizeof ops / sizeof *ops; k++) {
    const struct op *o = &ops[k];
    const uint64_t *edge = o->dbl == 1 ? edge_d : o->dbl == 2 ? edge_i : edge_s;
    int ne = o->dbl == 1 ? sizeof edge_d / 8 : o->dbl == 2 ? sizeof edge_i / 8 : sizeof edge_s / 8;
    for (unsigned mi = 0; mi < sizeof modes / sizeof *modes; mi++) {
      // the full special grid in nearest, truncate and FTZ+DAZ
      int grid = modes[mi] == 0x1f80 || modes[mi] == 0x7f80 || modes[mi] == 0x9fc0;
      for (int i = 0; i < ne; i++)
        for (int j = 0; j < (o->dbl == 2 ? 1 : grid ? ne : 1); j++) {
          uint32_t m = modes[mi];
          uint64_t r = o->f(edge[i], edge[j], &m);
          printf("%s %x %llx %llx %llx %x\n", o->name, modes[mi], (unsigned long long)edge[i],
                 (unsigned long long)edge[j], (unsigned long long)r, m);
        }
      for (int i = 0; i < 16; i++) {
        uint64_t a = rnd(o->dbl), b = rnd(o->dbl);
        uint32_t m = modes[mi];
        uint64_t r = o->f(a, b, &m);
        printf("%s %x %llx %llx %llx %x\n", o->name, modes[mi], (unsigned long long)a,
               (unsigned long long)b, (unsigned long long)r, m);
      }
    }
  }
  return 0;
}
