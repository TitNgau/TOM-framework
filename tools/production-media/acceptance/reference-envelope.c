/* Independently generate the benchmark's gain plane, a bounded block at a time. */
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    errno = 0;
    uint64_t count = strtoull(argv[1], NULL, 10);
    if (errno || count < 4) return 2;
    double samples[8192];
    uint64_t midpoint = count / 2;
    uint64_t final = count - 1;
    for (uint64_t next = 0; next < count;) {
        size_t amount = count - next < 8192 ? (size_t)(count - next) : 8192;
        for (size_t n = 0; n < amount; ++n) {
            uint64_t sample = next + n;
            double envelope;
            if (sample < midpoint) {
                envelope = 1.0 + (0.85 - 1.0) * (double)sample / (double)midpoint;
            } else {
                envelope = 0.85 + (1.0 - 0.85) * (double)(sample - midpoint) / (double)(final - midpoint);
            }
            samples[n] = 0.15 * envelope;
        }
        if (fwrite(samples, sizeof(samples[0]), amount, stdout) != amount) return 3;
        next += amount;
    }
    return fflush(stdout) != 0;
}
