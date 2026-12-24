// Linked into release builds only. A program built on a new system asks for the newest
// versions of a few glibc functions and then refuses to start on older distributions.
// These wrappers ask for the versions that every distribution has.

#include <stdarg.h>
#include <stdio.h>

#define HIDDEN __attribute__((visibility("hidden")))

#define OLD_1(type, name)                                                  \
    __asm__(".symver old_" #name "," #name "@GLIBC_2.2.5");                \
    extern type old_##name(type);                                          \
    HIDDEN type name(type x) { return old_##name(x); }

#define OLD_2(type, name)                                                  \
    __asm__(".symver old_" #name "," #name "@GLIBC_2.2.5");                \
    extern type old_##name(type, type);                                    \
    HIDDEN type name(type x, type y) { return old_##name(x, y); }

OLD_1(float, log10f)
OLD_1(float, acosf)
OLD_2(float, atan2f)
OLD_2(float, hypotf)
OLD_2(double, hypot)

// The C23 variants only add binary numbers such as 0b101, which nothing here reads.
__asm__(".symver old_strtol,strtol@GLIBC_2.2.5");
extern long old_strtol(const char *, char **, int);
HIDDEN long __isoc23_strtol(const char *text, char **end, int base) {
    return old_strtol(text, end, base);
}

__asm__(".symver old_vsscanf,__isoc99_vsscanf@GLIBC_2.7");
extern int old_vsscanf(const char *, const char *, va_list);
HIDDEN int __isoc23_sscanf(const char *text, const char *format, ...) {
    va_list args;
    va_start(args, format);
    int read = old_vsscanf(text, format, args);
    va_end(args);
    return read;
}
