#include <stdio.h>
#include "suite.c"
int main(void) {
    unsigned seeds[] = {0, 1, 7, 0x7fffffff, 0x80000000u, 0xdeadbeef, 123456789};
    struct { const char *n; u32 (*f)(u32); } t[] = {
        {"t_alu", t_alu}, {"t_muldiv", t_muldiv}, {"t_u64", t_u64}, {"t_control", t_control},
        {"t_bits", t_bits}, {"t_memory", t_memory}, {"t_float", t_float}, {"t_struct", t_struct}};
    for (unsigned i = 0; i < sizeof t / sizeof *t; i++)
        for (unsigned j = 0; j < sizeof seeds / sizeof *seeds; j++)
            printf("%s %u %u\n", t[i].n, seeds[j], t[i].f(seeds[j]));
    return 0;
}
