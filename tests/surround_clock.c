// Standalone simulator test. Use the same host FFmpeg as play-feed.
// cc -O2 -I"$prefix/include" -Iplyn/rust-modules/play-feed/src tests/surround_clock.c
// Add -L"$prefix/lib" -lavcodec-plx -lavutil-plx -lm -o /tmp/surround_clock
// LD_LIBRARY_PATH="$prefix/lib" /tmp/surround_clock
#include "surround.c"
#include <assert.h>

typedef struct { int count; int64_t first; } Sink;

static int emit(void *ctx, const uint8_t *data, int size, int64_t pts) {
    Sink *sink = ctx;
    assert(data && size == 2560);
    assert(pts == sink->first - 5333333 + sink->count * 32000000LL);
    sink->count++;
    return 1;
}

static Surround *open_pcm(int rate) {
    AVCodecParameters par = {
        .codec_type = AVMEDIA_TYPE_AUDIO,
        .codec_id = AV_CODEC_ID_PCM_S16LE,
        .sample_rate = rate,
        .ch_layout = AV_CHANNEL_LAYOUT_5POINT1,
    };
    Surround *s = luge_surround_new(&par, 0);
    assert(s);
    return s;
}

static AVPacket *pcm_packet(int samples) {
    AVPacket *p = av_packet_alloc();
    assert(p && !av_new_packet(p, samples * 12));
    memset(p->data, 0x33, p->size);
    return p;
}

static void clean_clock(int rate, int rounded) {
    AVPacket *p = pcm_packet(1000);
    Surround *s = open_pcm(rate);
    Sink sink = {0, 9000000000LL};
    // A seek must discard a partial frame and start a fresh clock.
    assert(!luge_surround_push(s, p, 0, emit, &sink));
    assert(!sink.count);
    luge_surround_free(s);
    s = open_pcm(rate);
    for (int i = 0; i < 600 * rate; i += 1000) {
        int64_t t = rounded ? av_rescale(i, 1000, rate) * 1000000 : av_rescale(i, 1000000000, rate);
        assert(!luge_surround_push(s, p, sink.first + t, emit, &sink));
    }
    assert(!luge_surround_push(s, NULL, 0, emit, &sink));
    assert(sink.count == 18751);
    printf("%d Hz rounded=%d seek+600s %d packet timestamps exact\n", rate, rounded, sink.count);
    luge_surround_free(s);
    av_packet_free(&p);
}

static void jitter(int drift) {
    // TrueHD-sized packets. Random jitter is applied after rounding. In
    // drift runs the source clock moves by another 500 ns on each packet.
    AVPacket *p = pcm_packet(40);
    Surround *s = open_pcm(48000);
    uint32_t seed = 9871;
    Sink sink = {0, 0};
    int fixes = 0, previous = -10000;
    for (int i = 0; i < 72000; i++) {
        seed = seed * 1664525u + 1013904223u;
        int64_t t = 9000000000LL + (drift
            ? av_rescale(i * 40, 1000000000, 48000) + i * 500LL * drift
            : av_rescale(i * 40, 1000, 48000) * 1000000 + ((int)(seed % 10000001) - 5000000));
        if (!i) sink.first = t;
        int64_t before = s->source_samples;
        assert(!luge_surround_push(s, p, t, emit, &sink));
        if (s->source_samples != before + 40) {
            assert(drift && i >= 22000);
            // A trim can span several adjacent 40-sample packets.
            if (i - previous > 1) {
                ++fixes;
                printf("correction start packet %d\n", i);
            }
            previous = i;
        }
        if (!drift) assert(s->source_samples == (i + 1) * 40);
        assert(llabs(t - sink.first - av_rescale(s->source_samples - 40, 1000000000, 48000)) < 12000000);
    }
    assert(fixes == (drift ? 3 : 0));
    printf("60s 72000 packets mode=%d corrections=%d delta=%lld samples\n",
           drift, fixes, (long long)(s->source_samples - 2880000));
    luge_surround_free(s);
    av_packet_free(&p);
}

int main(void) {
    setbuf(stdout, NULL);
    for (int drift = -1; drift <= 1; drift++) jitter(drift);
    for (int rounded = 0; rounded <= 1; rounded++) {
        clean_clock(48000, rounded);
        clean_clock(44100, rounded);
    }
}
