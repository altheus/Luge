// One decoder/encoder pair per demux epoch. Keep FFmpeg's versioned structures
// on this side of the boundary. The caller copies each packet before return.
#include <libavcodec/avcodec.h>
#include <libavutil/channel_layout.h>
#include <libavutil/samplefmt.h>
#include <math.h>

// The app loads only its bundled, version-checked libraries. Each instance
// borrows the exact entry points resolved by plx_media_codecs at boot.
#ifdef LUGE_BUNDLED
typedef struct {
    __typeof__(&av_frame_alloc) av_frame_alloc;
    __typeof__(&av_frame_free) av_frame_free;
    __typeof__(&av_frame_get_buffer) av_frame_get_buffer;
    __typeof__(&av_frame_make_writable) av_frame_make_writable;
    __typeof__(&av_frame_unref) av_frame_unref;
    __typeof__(&av_packet_alloc) av_packet_alloc;
    __typeof__(&av_packet_free) av_packet_free;
    __typeof__(&av_packet_unref) av_packet_unref;
    __typeof__(&av_rescale_q) av_rescale_q;
    __typeof__(&avcodec_alloc_context3) avcodec_alloc_context3;
    __typeof__(&avcodec_find_decoder) avcodec_find_decoder;
    __typeof__(&avcodec_find_encoder_by_name) avcodec_find_encoder_by_name;
    __typeof__(&avcodec_free_context) avcodec_free_context;
    __typeof__(&avcodec_open2) avcodec_open2;
    __typeof__(&avcodec_parameters_to_context) avcodec_parameters_to_context;
    __typeof__(&avcodec_receive_frame) avcodec_receive_frame;
    __typeof__(&avcodec_receive_packet) avcodec_receive_packet;
    __typeof__(&avcodec_send_frame) avcodec_send_frame;
    __typeof__(&avcodec_send_packet) avcodec_send_packet;
    unsigned max_decode_errors;
} Api;
#define CALL(name) s->api->name
#else
#define CALL(name) name
#endif

typedef struct {
#ifdef LUGE_BUNDLED
    const Api *api;
#endif
    AVCodecContext *decoder, *encoder;
    AVFrame *input, *output;
    AVPacket *packet;
    int fill, started, before_sync;
    int64_t origin, samples, received, position;
    int rate;
    unsigned errors;
    int64_t clock_origin, source_samples, trim;
    float history[64][6];
    float filter[160][64];
} Surround;

typedef int (*Emit)(void *, const uint8_t *, int, int64_t);

void luge_surround_free(Surround *s) {
    if (!s) return;
    CALL(avcodec_free_context)(&s->decoder);
    CALL(avcodec_free_context)(&s->encoder);
    CALL(av_frame_free)(&s->input);
    CALL(av_frame_free)(&s->output);
    CALL(av_packet_free)(&s->packet);
    free(s);
}

static int open_encoder(Surround *s, const AVCodec *enc) {
    AVCodecContext *e = s->encoder;
    e->sample_rate = 48000;
    e->time_base = (AVRational){1, 48000};
    e->sample_fmt = AV_SAMPLE_FMT_FLTP;
    e->bit_rate = 640000;
    e->ch_layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_5POINT1;
    if (CALL(avcodec_open2)(e, enc, NULL) < 0 || e->frame_size != 1536) return -1;
    return 0;
}

// Matroska integer PCM can carry a channel count without a speaker mask.
// Match FFmpeg's conventional 5.1 and 7.1 orders for those streams only.
// Keep explicit layouts and let compressed decoders identify their channels.
static void pcm_layout(AVCodecContext *decoder) {
    AVChannelLayout *layout = &decoder->ch_layout;
    if (layout->order != AV_CHANNEL_ORDER_UNSPEC) return;
    switch (decoder->codec_id) {
    case AV_CODEC_ID_PCM_S16LE: case AV_CODEC_ID_PCM_S16BE:
    case AV_CODEC_ID_PCM_S24LE: case AV_CODEC_ID_PCM_S24BE:
    case AV_CODEC_ID_PCM_S32LE: case AV_CODEC_ID_PCM_S32BE:
        if (layout->nb_channels == 6)
            *layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_5POINT1_BACK;
        else if (layout->nb_channels == 8)
            *layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_7POINT1;
        break;
    default:
        break;
    }
}

Surround *luge_surround_new(const AVCodecParameters *par,
#ifdef LUGE_BUNDLED
    const Api *api
#else
    int plus
#endif
) {
    if (!par || (par->sample_rate != 48000 && par->sample_rate != 44100 && par->sample_rate != 96000)
        || par->ch_layout.nb_channels < 3 || par->ch_layout.nb_channels > 8) return NULL;
    Surround *s = calloc(1, sizeof(*s));
    if (!s) return NULL;
#ifdef LUGE_BUNDLED
    s->api = api;
#endif
    s->rate = par->sample_rate;
    // Rational 147/160 or 2/1. The symmetric FIR waits for the right
    // half of each window, without shifting the presentation timestamp.
    if (s->rate != 48000) {
        double cutoff = s->rate == 96000 ? .46 : .94;
        for (int phase = 0; phase < (s->rate == 96000 ? 1 : 160); ++phase) {
            double sum = 0;
            for (int k = 0; k < 64; ++k) {
                double x = k - 31 - phase / 160.;
                double a = 3.141592653589793 * x;
                double window = .42 + .5*cos(a/32.) + .08*cos(a/16.);
                sum += s->filter[phase][k] = window * (x == 0 ? cutoff : sin(a*cutoff)/a);
            }
            for (int k = 0; k < 64; ++k) s->filter[phase][k] /= sum;
        }
    }
    const AVCodec *dec = CALL(avcodec_find_decoder)(par->codec_id);
#ifdef LUGE_BUNDLED
    const AVCodec *enc = CALL(avcodec_find_encoder_by_name)("ac3");
#else
    const AVCodec *enc = avcodec_find_encoder_by_name(plus ? "eac3" : "ac3");
#endif
    if (!dec || !enc) goto fail;
    s->decoder = CALL(avcodec_alloc_context3)(dec);
    s->encoder = CALL(avcodec_alloc_context3)(enc);
    s->input = CALL(av_frame_alloc)();
    s->output = CALL(av_frame_alloc)();
    s->packet = CALL(av_packet_alloc)();
    if (!s->decoder || !s->encoder || !s->input || !s->output || !s->packet ||
        CALL(avcodec_parameters_to_context)(s->decoder, par) < 0) goto fail;
    pcm_layout(s->decoder);
    if (CALL(avcodec_open2)(s->decoder, dec, NULL) < 0) goto fail;
    if (open_encoder(s, enc) < 0) goto fail;
    AVCodecContext *e = s->encoder;
    s->output->format = e->sample_fmt;
    s->output->sample_rate = e->sample_rate;
    s->output->nb_samples = e->frame_size;
    s->output->ch_layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_5POINT1;
    if (CALL(av_frame_get_buffer)(s->output, 0) < 0) goto fail;
    return s;
fail:
    luge_surround_free(s);
    return NULL;
}

static int encode(Surround *s, AVFrame *frame, Emit emit, void *ctx) {
    if (frame) {
        frame->pts = s->samples;
        s->samples += frame->nb_samples;
        s->fill = 0;
    }
    if (CALL(avcodec_send_frame)(s->encoder, frame) < 0) return -1;
    for (;;) {
        int r = CALL(avcodec_receive_packet)(s->encoder, s->packet);
        if (r == AVERROR(EAGAIN) || r == AVERROR_EOF) return 0;
        if (r < 0 || s->packet->pts == AV_NOPTS_VALUE) return -1;
        // Encoder packet timestamps already include initial_padding.
        int64_t offset = CALL(av_rescale_q)(s->packet->pts, (AVRational){1,48000}, (AVRational){1,1000000000});
        int ok = emit(ctx, s->packet->data, s->packet->size, av_sat_add64(s->origin, offset));
        CALL(av_packet_unref)(s->packet);
        if (!ok) return -1;
    }
}

static int output_sample(Surround *s, const float *v, Emit emit, void *ctx) {
    if (!s->fill && CALL(av_frame_make_writable)(s->output) < 0) return -1;
    for (int c = 0; c < 6; ++c)
        ((float *)s->output->data[c])[s->fill] = .95f * av_clipf(v[c], -1.f, 1.f);
    return ++s->fill == 1536 ? encode(s, s->output, emit, ctx) : 0;
}

static int resample(Surround *s, const float *v, Emit emit, void *ctx) {
    if (s->rate == 48000) return output_sample(s, v, emit, ctx);
    memcpy(s->history[s->received++ % 64], v, 6*sizeof(float));
    while (s->position / 48000 + 32 < s->received) {
        float mixed[6] = {0};
        const float *weights = s->filter[(s->position % 48000) / 300];
        for (int k = 0; k < 64; ++k) {
            const float *sample = s->history[(s->position / 48000 + 33 + k) % 64];
            for (int c = 0; c < 6; ++c) mixed[c] += weights[k] * sample[c];
        }
        if (output_sample(s,mixed,emit,ctx) < 0) return -1;
        s->position += s->rate;
    }
    return 0;
}

static int fold(Surround *s, Emit emit, void *ctx) {
    AVFrame *f = s->input;
    const AVChannelLayout *layout = &f->ch_layout;
    if (s->decoder->codec_id == AV_CODEC_ID_AAC && layout->nb_channels != 6) return -1;
    if (f->sample_rate != s->rate || layout->order != AV_CHANNEL_ORDER_NATIVE ||
        layout->nb_channels < 3 || layout->nb_channels > 8) return -1;
    // At this point only complete, named speaker positions can be folded.
    const uint64_t mask = layout->u.mask;
    if ((mask & AV_CH_LAYOUT_STEREO) != AV_CH_LAYOUT_STEREO ||
        (mask & ~(AV_CH_LAYOUT_7POINT1 | AV_CH_BACK_CENTER))) return -1;
    int map[11], count = 0;
    for (int c = 0; c < 11; ++c) map[c] = (mask & (1ULL << c)) ? count++ : 8;
    if (count != layout->nb_channels) return -1;
    int format = f->format;
    if (format == AV_SAMPLE_FMT_S16P) format = AV_SAMPLE_FMT_S16;
    if (format == AV_SAMPLE_FMT_S32P) format = AV_SAMPLE_FMT_S32;
    if (format == AV_SAMPLE_FMT_FLTP) format = AV_SAMPLE_FMT_FLT;
    int planar = format != f->format;
    if (format != AV_SAMPLE_FMT_S16 && format != AV_SAMPLE_FMT_S32 && format != AV_SAMPLE_FMT_FLT) return -1;
    int n = layout->nb_channels;
    int skip = s->trim < f->nb_samples ? (int)s->trim : f->nb_samples;
    s->trim -= skip;
    s->source_samples += f->nb_samples - skip;
    for (int i = skip; i < f->nb_samples; ++i) {
        float v[9] = {0};
        for (int c = 0; c < n; ++c) {
            const void *data = f->extended_data[planar ? c : 0];
            int at = planar ? i : i * n + c;
            v[c] = format == AV_SAMPLE_FMT_FLT ? ((const float *)data)[at] :
                format == AV_SAMPLE_FMT_S16 ? ((const int16_t *)data)[at] / 32768.f :
                ((const int32_t *)data)[at] / 2147483648.f;
            if (!isfinite(v[c])) return -1;
        }
        // Native 7.1 is FL FR FC LFE BL BR SL SR. Preserve left/right
        // separation. FFmpeg 9.1 libswresample/rematrix.c adds back to
        // existing side at -3 dB. Normalize that row to unity so even
        // identical full-scale channels fit, then leave 5% headroom.
        float out[6] = {v[map[0]],v[map[1]],v[map[2]],v[map[3]],0,0};
        for (int side = 0; side < 2; ++side) {
            float back = v[map[4+side]], same = v[map[9+side]];
            if (map[4+side] != 8 && map[9+side] != 8)
                out[4+side] = back * .41421356f + same * .58578644f;
            else out[4+side] = back + same;
            if (map[8] != 8)
                out[4+side] = out[4+side] * .58578644f + v[map[8]] * .41421356f;
        }
        if (resample(s,out,emit,ctx) < 0) return -1;
    }
    return 0;
}

// Count decoder failures only. Allocation, encoder, layout and sink errors
// must reach the caller immediately. File and VOD use this same state.
static int damaged(Surround *s, int error) {
#ifdef LUGE_BUNDLED
    unsigned limit = s->api->max_decode_errors;
#else
    unsigned limit = 50;
#endif
    return error != AVERROR(ENOMEM) && ++s->errors <= limit ? 0 : -1;
}

// Compare absolute input sample positions, never successive rounded durations.
// Keep the clock before the resampling filter and AC-3 overlap delay.
static int align_packet(Surround *s, int64_t pts, Emit emit, void *ctx) {
    if (!s->started) {
        s->origin = s->clock_origin = pts == AV_NOPTS_VALUE ? 0 : pts;
        s->started = 1;
        return 0;
    }
    if (pts == AV_NOPTS_VALUE) return 0;
    int64_t elapsed = CALL(av_rescale_q)(s->source_samples, (AVRational){1,s->rate}, (AVRational){1,1000000000});
    int64_t delta = av_sat_sub64(pts, av_sat_add64(s->clock_origin, elapsed));
    // A single correction may span many sub-millisecond TrueHD packets.
    // Finish it unless the timestamps themselves changed course.
    const int64_t tolerance = 11000001;
    if (s->trim) {
        int64_t pending = CALL(av_rescale_q)(s->trim, (AVRational){1,s->rate}, (AVRational){1,1000000000});
        int64_t residual = av_sat_add64(delta, pending);
        if (residual >= -tolerance && residual <= tolerance) return 0;
        s->trim = 0;
    }
    // The anchor and current timestamp may each have 5 ms of jitter
    // and 0.5 ms of Matroska rounding. Compare to the absolute sample
    // clock so smaller errors accumulate only when the clocks drift.
    if (delta >= -tolerance && delta <= tolerance) return 0;
    if (delta > 2000000000) {
        // Bound silence and discard any partial frame and overlap history.
        const AVCodec *enc = s->encoder->codec;
        CALL(avcodec_free_context)(&s->encoder);
        s->encoder = CALL(avcodec_alloc_context3)(enc);
        if (!s->encoder || open_encoder(s, enc) < 0) return -1;
        // Preserve the established offset if an earlier input clock reset.
        s->origin = av_sat_add64(av_sat_add64(s->origin, elapsed), delta);
        s->fill = s->samples = s->received = s->position = s->source_samples = 0;
        memset(s->history, 0, sizeof(s->history));
        s->clock_origin = pts;
        return 0;
    }
    if (delta < -2000000000) {
        // A reset of the input time base cannot rewind the output clock.
        s->clock_origin = av_sat_sub64(pts, elapsed);
        return 0;
    }
    int64_t count = CALL(av_rescale_q)(delta, (AVRational){1,1000000000}, (AVRational){1,s->rate});
    if (count < 0) s->trim = -count;
    const float silence[6] = {0};
    for (int64_t i = 0; i < count; ++i) {
        if (resample(s, silence, emit, ctx) < 0) return -1;
        ++s->source_samples;
    }
    return 0;
}

int luge_surround_push(Surround *s, const AVPacket *packet, int64_t pts, Emit emit, void *ctx) {
    // As in ff_pcm::SyncWait, seek may land up to 128 packets before
    // TrueHD major sync. Anchor only on the first decodable packet.
    if (!s->started && packet && s->decoder->codec_id == AV_CODEC_ID_TRUEHD &&
        (packet->size < 8 || memcmp(packet->data + 4, "\xf8\x72\x6f\xba", 4) != 0))
        return ++s->before_sync <= 512 ? 0 : -1;
    // A seek can land after the last audio AU or TrueHD major sync.
    // There is nothing to drain. Never synthesize a first audio timestamp.
    if (!s->started && !packet) return 0;
    int sent = CALL(avcodec_send_packet)(s->decoder, packet);
    if (sent < 0) return packet ? damaged(s, sent) : -1;
    int first = packet != NULL;
    for (;;) {
        int r = CALL(avcodec_receive_frame)(s->decoder, s->input);
        if (r == AVERROR(EAGAIN) || r == AVERROR_EOF) break;
        if (r < 0) return packet ? damaged(s, r) : -1;
        if (first && align_packet(s, pts, emit, ctx) < 0) return -1;
        first = 0;
        if (fold(s, emit, ctx) < 0) return -1;
        CALL(av_frame_unref)(s->input);
    }
    s->errors = 0;
    if (packet) return 0;
    if (s->rate != 48000) {
        const float zero[6] = {0};
        for (int i = 0; i < 32; ++i)
            if (resample(s,zero,emit,ctx) < 0) return -1;
    }
    // FFmpeg 9.1 AC-3 takes a short final frame and drains its own
    // 256-sample overlap. A hand-padded full frame adds an extra AU.
    if (s->fill) {
        s->output->nb_samples = s->fill;
        if (encode(s, s->output, emit, ctx) < 0) return -1;
    }
    return encode(s, NULL, emit, ctx);
}

#ifdef LUGE_BUNDLED
// ADTS conveys the actual speaker positions. Refuse a decoded layout
// that contradicts the negotiated six-channel VOD track.
Surround *luge_surround_adts(int rate, const Api *api) {
    AVCodecParameters par = {0};
    par.codec_type = AVMEDIA_TYPE_AUDIO;
    par.codec_id = AV_CODEC_ID_AAC;
    par.sample_rate = rate;
    par.ch_layout.nb_channels = 6;
    return luge_surround_new(&par, api);
}
#endif
