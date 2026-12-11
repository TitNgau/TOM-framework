/* Compare all normalized PCM samples from two independent decoders. */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    FILE *left = fopen(argv[1],"rb");
    FILE *right = fopen(argv[2],"rb");
    if (!left || !right) return 3;
    float a[32768], b[32768];
    uint64_t count = 0, unequal = 0;
    double maximum = 0, cumulative_error = 0;
    for (;;) {
        size_t n = fread(a,sizeof(float),32768,left);
        size_t m = fread(b,sizeof(float),32768,right);
        if (n != m || ferror(left) || ferror(right)) return 4;
        if (n == 0) break;
        count += n;
        for (size_t i = 0; i < n; i++) {
            double error = fabs((double)a[i] - (double)b[i]);
            if (!isfinite(error)) return 5;
            unequal += error != 0;
            cumulative_error += error * error;
            if (error > maximum) maximum = error;
        }
    }
    if (!count) return 6;
    printf("{\"samples\":%llu,\"different\":%llu,\"max_abs\":%.17g,\"rms\":%.17g}\n",
           (unsigned long long)count,(unsigned long long)unequal,maximum,sqrt(cumulative_error/(double)count));
    fclose(right);
    fclose(left);
    return 0;
}
