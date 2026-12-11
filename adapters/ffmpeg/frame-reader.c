/* Seekable display-frame worker. The host supplies an already authorized descriptor. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef __APPLE__
#include <pthread.h>
#endif
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/imgutils.h>
#include <libswscale/swscale.h>

struct Reader {
    AVFormatContext *input;
    AVCodecContext *codec;
    AVFrame *frame;
    AVPacket *packet;
    struct SwsContext *scale;
    uint8_t *pixels[4];
    int strides[4];
    int width, height, format, matrix, full_range;
    int stream;
    int drained;
    uint64_t max_bytes;
};

static int next_frame(struct Reader *reader) {
    for (;;) {
        int rc = avcodec_receive_frame(reader->codec, reader->frame);
        if (rc != AVERROR(EAGAIN)) return rc;
        if (reader->drained) return AVERROR_EOF;
        while ((rc = av_read_frame(reader->input, reader->packet)) == 0) {
            if (reader->packet->stream_index == reader->stream) break;
            av_packet_unref(reader->packet);
        }
        if (rc == AVERROR_EOF) {
            reader->drained = 1;
            rc = avcodec_send_packet(reader->codec, NULL);
        } else if (rc >= 0) {
            rc = avcodec_send_packet(reader->codec, reader->packet);
        }
        av_packet_unref(reader->packet);
        if (rc < 0) return rc;
    }
}

static int send_frame(struct Reader *reader, int64_t pts, int64_t anchor, int sequential) {
    if (!sequential) {
        int rc = av_seek_frame(reader->input, reader->stream, anchor, AVSEEK_FLAG_BACKWARD);
        if (rc < 0) return rc;
        avcodec_flush_buffers(reader->codec);
        reader->drained = 0;
    }
    uint64_t decoded = 0;
    for (;;) {
        av_frame_unref(reader->frame);
        int rc = next_frame(reader);
        if (rc < 0) return rc;
        decoded++;
        int64_t actual = reader->frame->best_effort_timestamp;
        if (actual == AV_NOPTS_VALUE || actual > pts) return AVERROR_INVALIDDATA;
        if (actual == pts) break;
    }
    int width = reader->frame->width, height = reader->frame->height;
    if (av_image_check_size(width, height, 0, NULL) < 0
        || (uint64_t) width * height * 3 > reader->max_bytes) return AVERROR(EINVAL);
    int format = reader->frame->format;
    int space = reader->frame->colorspace == AVCOL_SPC_BT709 ? SWS_CS_ITU709 : SWS_CS_DEFAULT;
    int full = reader->frame->color_range == AVCOL_RANGE_JPEG;
    if (reader->width != width || reader->height != height || reader->format != format
        || reader->matrix != space || reader->full_range != full) {
        reader->scale = sws_getCachedContext(reader->scale, width, height, format,
                                            width, height, AV_PIX_FMT_RGB24, SWS_BILINEAR,
                                            NULL, NULL, NULL);
        if (!reader->scale) return AVERROR(ENOMEM);
        const int *matrix = sws_getCoefficients(space);
        if (sws_setColorspaceDetails(reader->scale, matrix, full, matrix, 1, 0, 1 << 16, 1 << 16) < 0)
            return AVERROR(EINVAL);
        if (reader->width != width || reader->height != height) {
            av_freep(&reader->pixels[0]);
            int size = av_image_alloc(reader->pixels, reader->strides, width, height, AV_PIX_FMT_RGB24, 32);
            if (size < 0) return size;
        }
        reader->width = width;
        reader->height = height;
        reader->format = format;
        reader->matrix = space;
        reader->full_range = full;
    }
    int rc = sws_scale(reader->scale, (const uint8_t *const *)reader->frame->data,
                       reader->frame->linesize, 0, height, reader->pixels, reader->strides);
    if (rc != height || printf("ok %" PRId64 " %d %d %" PRIu64 "\n", pts, width, height, decoded) <= 0)
        return AVERROR_INVALIDDATA;
    size_t row_bytes = (size_t)width * 3;
    if ((size_t)reader->strides[0] == row_bytes) {
        size_t length = row_bytes * (size_t)height;
        return fwrite(reader->pixels[0], 1, length, stdout) == length ? 0 : AVERROR(EIO);
    }
    for (int y = 0; y < height; y++) {
        if (fwrite(reader->pixels[0] + (size_t)reader->strides[0] * y, 1, row_bytes, stdout) != row_bytes)
            return AVERROR(EIO);
    }
    rc = 0;
    return rc;
}

int main(int argc, char **argv) {
    if (argc != 4) return 64;
#ifdef __APPLE__
    if (getenv("TOM_FRAME_READER_INTERACTIVE"))
        (void)pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0);
#endif
    struct Reader reader = {0};
    reader.stream = atoi(argv[1]);
    reader.max_bytes = strtoull(argv[2], NULL, 10);
    if (reader.stream < 0 || reader.max_bytes < 3) return 64;
    AVDictionary *options = NULL;
    av_dict_set(&options, "fd", argv[3], 0);
    av_dict_set(&options, "protocol_whitelist", "fd", 0);
    av_dict_set(&options, "format_whitelist", "mov,matroska,png_pipe,jpeg_pipe", 0);
    int rc = avformat_open_input(&reader.input, "fd:", NULL, &options);
    av_dict_free(&options);
    if (rc < 0) goto done;
    rc = AVERROR_INVALIDDATA;
    if ((unsigned)reader.stream >= reader.input->nb_streams
        && avformat_find_stream_info(reader.input, NULL) < 0) goto done;
    if ((unsigned)reader.stream >= reader.input->nb_streams) goto done;
    AVCodecParameters *params = reader.input->streams[reader.stream]->codecpar;
    if (params->codec_type != AVMEDIA_TYPE_VIDEO) goto done;
    if ((params->width <= 0 || params->height <= 0 || params->codec_id == AV_CODEC_ID_NONE)
        && avformat_find_stream_info(reader.input, NULL) < 0) goto done;
    const AVCodec *decoder = avcodec_find_decoder(params->codec_id);
    if (!decoder) goto done;
    reader.codec = avcodec_alloc_context3(decoder);
    reader.frame = av_frame_alloc();
    reader.packet = av_packet_alloc();
    if (!reader.codec || !reader.frame || !reader.packet) goto done;
    if (avcodec_parameters_to_context(reader.codec, params) < 0) goto done;
    reader.codec->thread_count = params->width >= 2560 ? 4 : 2;
    reader.codec->max_pixels = (int64_t) (reader.max_bytes / 3);
    if (avcodec_open2(reader.codec, decoder, NULL) < 0) goto done;
    int64_t pts, anchor;
    int sequential;
    rc = 0;
    while (scanf("%" SCNd64 " %" SCNd64 " %d", &pts, &anchor, &sequential) == 3) {
        rc = send_frame(&reader, pts, anchor, sequential);
        if (rc < 0) {
            printf("error %d\n", rc);
            fflush(stdout);
            break;
        }
        if (fflush(stdout) == EOF) { rc = AVERROR(EIO); break; }
    }
done:
    av_freep(&reader.pixels[0]);
    sws_freeContext(reader.scale);
    av_packet_free(&reader.packet);
    av_frame_free(&reader.frame);
    avcodec_free_context(&reader.codec);
    avformat_close_input(&reader.input);
    return rc < 0;
}
