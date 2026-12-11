/* Encode a verified little-endian mono F32 stream with public libmp3lame. */
#include <errno.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <lame/lame.h>

static int write_chunk(FILE *file, const unsigned char *buffer, int size) {
    return size >= 0 && fwrite(buffer, 1, (size_t)size, file) == (size_t)size ? 0 : -1;
}

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--version") == 0) {
        printf("libmp3lame %s\n", get_lame_version());
        return 0;
    }
    if (argc != 6) return 64;
    errno = 0;
    char *tail = NULL;
    long rate = strtol(argv[1], &tail, 10);
    if (errno || *tail || rate < 8000 || rate > 48000) return 64;
    long bitrate = strtol(argv[2], &tail, 10);
    if (errno || *tail || bitrate < 8 || bitrate > 320) return 64;
    uint64_t frames = strtoull(argv[3], &tail, 10);
    if (errno || *tail || !frames || sizeof(float) != 4) return 64;

    int stereo = strcmp(argv[4], "s16-stereo") == 0;
    if (!stereo && strcmp(argv[4], "f32-mono") != 0) return 64;

    lame_t codec = lame_init();
    if (!codec) return 70;
    int rc = 1;
    FILE *file = NULL;
    if (lame_set_in_samplerate(codec, (int)rate) < 0 ||
        lame_set_out_samplerate(codec, (int)rate) < 0 ||
        lame_set_num_channels(codec, 1) < 0 ||
        lame_set_mode(codec, MONO) < 0 ||
        lame_set_VBR(codec, vbr_abr) < 0 ||
        lame_set_VBR_mean_bitrate_kbps(codec, (int)bitrate) < 0 ||
        lame_set_bWriteVbrTag(codec, 1) < 0 ||
        lame_init_params(codec) < 0) goto done;

    file = fopen(argv[5], "w+bx");
    if (!file) goto done;
    float plane[16384];
    unsigned char encoded[16384 * 5 / 4 + 7200];
    uint64_t remaining = frames;
    int16_t interleaved[16384 * 2];
    while (remaining != 0) {
        size_t n = remaining < 16384 ? (size_t)remaining : 16384;
        if (stereo) {
            if (fread(interleaved, sizeof(int16_t) * 2, n, stdin) != n) goto done;
            const float coefficient = 0.7071067811865475f / 32768.0f;
            for (size_t i = 0; i < n; ++i)
                plane[i] = interleaved[2 * i] * coefficient + interleaved[2 * i + 1] * coefficient;
        } else if (fread(plane, sizeof(plane[0]), n, stdin) != n) {
            goto done;
        }
        remaining -= n;
        int size = lame_encode_buffer_ieee_float(codec, plane, plane, (int)n, encoded, sizeof(encoded));
        if (write_chunk(file, encoded, size) < 0) goto done;
    }
    if ((!stereo && fgetc(stdin) != EOF) || ferror(stdin)) goto done;
    int size = lame_encode_flush(codec, encoded, sizeof(encoded));
    if (write_chunk(file, encoded, size) < 0 || fflush(file) != 0) goto done;
    lame_mp3_tags_fid(codec, file);
    if (ferror(file) || fflush(file) != 0) goto done;
    rc = 0;
done:
    if (file && fclose(file) != 0) rc = 1;
    if (rc != 0) fprintf(stderr, "mp3 writer failed (input, encoder, or output)\n");
    lame_close(codec);
    return rc;
}
