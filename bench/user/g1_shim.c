// Step G1: runs llama2.c's run.c, unmodified, with the model and the tokenizer
// embedded in the binary (a RunuX file holds 64 KiB at most). run.c is built
// with -Dmain=llama_main; the linker redirects its file calls here (--wrap).
// The command line is fixed: whatever arguments the loader passes are ignored.
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/types.h>
#include <termios.h>
#include <time.h>
#include <x86intrin.h>

extern const unsigned char g1_model[], g1_model_end[];
extern const unsigned char g1_tok[], g1_tok_end[];
int llama_main(int argc, char **argv);

FILE *__real_fopen(const char *path, const char *mode);
int __real_open(const char *path, int flags, ...);
int __real_close(int fd);
void *__real_mmap(void *addr, size_t len, int prot, int flags, int fd, off_t off);
int __real_munmap(void *addr, size_t len);

#define MODEL_FD 1000

FILE *__wrap_fopen(const char *path, const char *mode) {
    if (strcmp(path, "model.bin") == 0)
        return fmemopen((void *)g1_model, (size_t)(g1_model_end - g1_model), "r");
    if (strcmp(path, "tok.bin") == 0)
        return fmemopen((void *)g1_tok, (size_t)(g1_tok_end - g1_tok), "r");
    return __real_fopen(path, mode);
}

int __wrap_open(const char *path, int flags, int mode) {
    if (strcmp(path, "model.bin") == 0)
        return MODEL_FD;
    return __real_open(path, flags, mode);
}

int __wrap_close(int fd) { return fd == MODEL_FD ? 0 : __real_close(fd); }

void *__wrap_mmap(void *addr, size_t len, int prot, int flags, int fd, off_t off) {
    if (fd == MODEL_FD)
        return (void *)(g1_model + off);
    return __real_mmap(addr, len, prot, flags, fd, off);
}

int __wrap_munmap(void *addr, size_t len) {
    return addr == (void *)g1_model ? 0 : __real_munmap(addr, len);
}

// run.c flushes after every token, so its tok/s includes the cost of the console.
// Built with -DG1_BUFFERED, those flushes are held back until generation ends,
// which leaves the computation alone in the figure.
static int hold;
int __real_fflush(FILE *f);
int __wrap_fflush(FILE *f) { return hold && f == stdout ? 0 : __real_fflush(f); }

#ifndef G1_TEMPERATURE
#define G1_TEMPERATURE "0.0"
#endif

int main(void) {
#ifdef G1_BUFFERED
    static char buffer[1 << 16];
    setvbuf(stdout, buffer, _IOFBF, sizeof buffer);
#endif
    static char *args[] = {"run", "model.bin", "-z", "tok.bin", "-t", G1_TEMPERATURE, "-s", "1",
                           "-n", "512", "-i", "Once upon a time", NULL};
    puts("G1 BEGIN");
    fflush(stdout);
    // tok/s comes from the guest's own clock: print what that clock says one
    // second of the CPU's cycle counter is, to compare the two systems' clocks.
    struct timespec a, b;
    clock_gettime(CLOCK_MONOTONIC, &a);
    unsigned long long c0 = __rdtsc();
#ifdef G1_BUFFERED
    hold = 1;
#endif
    int status = llama_main((int)(sizeof args / sizeof *args) - 1, args);
    unsigned long long c1 = __rdtsc();
    hold = 0;
    clock_gettime(CLOCK_MONOTONIC, &b);
    puts("G1 END");
    double s = (double)(b.tv_sec - a.tv_sec) + 1e-9 * (double)(b.tv_nsec - a.tv_nsec);
    printf("G1 CLOCK seconds=%.4f tsc_mhz=%.1f\n", s, (double)(c1 - c0) / s / 1e6);
    // As /init on Linux, exiting stops the machine: let the serial line drain
    // first. (RunuX has no terminals and answers ENOTTY.)
    fflush(stdout);
    tcdrain(1);
    return status;
}
