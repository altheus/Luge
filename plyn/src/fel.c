/* Profile 7 Feed parser adapter. GPL-3.0-or-later, see LICENSE.
 * Keep LG's existing named h265-parse request as the sole substitution point.
 * The bundled bin makes its own unnamed h265parse through the ordinary path. */
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#define FEL_DIR "/tmp/plfel"
#define FEL_PLUGIN "libgstdovifel.so"

extern FILE *elogf;
enum { OFF, WAITING, INSTALLED, FAILED };
static int pipeline;
static int status(void) { return __atomic_load_n(&pipeline, __ATOMIC_ACQUIRE); }
static void set_status(int s) { __atomic_store_n(&pipeline, s, __ATOMIC_RELEASE); }
int plx_fel_failed(void) { return status() == FAILED; }

/* What the last Profile 7 film used: 0 unknown, 1 both layers,
 * 2 no full enhancement layer. */
static int outcome;
int plx_fel_outcome(void) { return __atomic_load_n(&outcome, __ATOMIC_ACQUIRE); }

static void refuse(const char *why) {
    if (plx_fel_failed()) return; /* keep the first reason */
    set_status(FAILED);
    if (elogf) {
        fprintf(elogf, "fel: Profile 7 refused (%s)\n", why);
        fflush(elogf);
    }
}

/* As in platform-webos/webos.rs, use the jail-visible Starfish release and machineName.
 * Reject partial reads, ambiguous keys and unknown machine families. */
static int read_text(const char *path, char *out, size_t cap) {
    FILE *f = fopen(path, "r");
    if (!f) return 0;
    size_t n = fread(out, 1, cap, f);
    int ok = n && n < cap && feof(f) && !ferror(f) && !memchr(out, 0, n);
    fclose(f);
    if (ok) out[n] = 0;
    return ok;
}

static const char *value(char *s) {
    size_t n = strlen(s);
    if (n >= 2 && (*s == '"' || *s == '\'') && s[n-1] == *s) {
        s[n-1] = 0;
        return s+1;
    }
    return s;
}

static int release(char *text) {
    const char *id = NULL, *version = NULL;
    char *save = NULL;
    for (char *s = strtok_r(text, "\r\n", &save); s; s = strtok_r(NULL, "\r\n", &save)) {
        if (!strncmp(s, "ID=", 3)) {
            if (id) return 0;
            id = value(s+3);
        } else if (!strncmp(s, "VERSION_ID=", 11)) {
            if (version) return 0;
            version = value(s+11);
        }
    }
    if (!id || strcmp(id, "starfish") || !version) return 0;
    if (!strcmp(version, "6.5.3")) return 6;
    if (strncmp(version, "10.", 3) && strncmp(version, "11.", 3)) return 0;
    const char *part = version+3;
    size_t n = strspn(part, "0123456789");
    if (!n || part[n] != '.') return 0;
    part += n+1;
    return *part && !part[strspn(part, "0123456789")] ? (version[1] == '0' ? 10 : 11) : 0;
}

/* Return -1 for missing/unreadable/empty, 0 for absent, 1 for present.
 * Match the plugin's mapped-file test, including bytes after embedded NULs. */
static int marker(const char *path, const char *needle) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return -1;
    struct stat st;
    int result = -1;
    if (!fstat(fd, &st) && S_ISREG(st.st_mode) && st.st_size > 0 && st.st_size <= 128*1024*1024) {
        size_t n = (size_t)st.st_size;
        void *bytes = mmap(NULL, n, PROT_READ, MAP_PRIVATE, fd, 0);
        if (bytes != MAP_FAILED) {
            result = memmem(bytes, n, needle, strlen(needle)) != NULL;
            munmap(bytes, n);
        }
    }
    close(fd);
    return result;
}

/* dts_restore_plus a808734, FIRMWARE-COMPATIBILITY.md and gstdovifel.c.
 * Only the modern plugin distinguishes two forms. Never guess its form from
 * a micro version when firmware is invisible. G4/G5 already use VX on OS 10. */
static int select_build(const char *soc, int os, unsigned major, unsigned minor,
                        unsigned micro, int shvc, int vx, int alt) {
    if (major != 1 || shvc != 1 || (vx >= 0 && alt >= 0 && vx != alt)) return 0;
    if (vx < 0) vx = alt;
    if (os == 6 && !strcmp(soc, "o20n") && minor == 16 && micro == 2 && vx != 1) return 1;
    if (minor != 24 || vx < 0) return 0;
    int g = !strcmp(soc, "o24") || !strcmp(soc, "o24n");
    int c = !strcmp(soc, "o22") || !strcmp(soc, "o22n") ||
            !strcmp(soc, "o22n2") || !strcmp(soc, "o22n3");
    if (os == 10 && micro == 0 && (c || g) && vx == g) return 2;
    if (os == 11 && micro == 10 && vx && (c || g || !strcmp(soc, "o26"))) return 2;
    return 0;
}

static int detector_form;
static int detect(void) {
    void (*version)(unsigned *, unsigned *, unsigned *, unsigned *) = dlsym(RTLD_NEXT, "gst_version");
    char os[4096], soc[128];
    if (!version || !read_text("/usr/lib/os-release", os, sizeof os) ||
        !read_text("/etc/prefs/properties/machineName", soc, sizeof soc)) return 0;
    soc[strcspn(soc, "\r\n")] = 0;
    soc[strcspn(soc, ".-")] = 0;
    unsigned major, minor, micro, nano;
    version(&major, &minor, &micro, &nano);
    int vx = marker("/lib/firmware/vdec.bin", "vx_codec");
    int alt = marker("/usr/lib/firmware/vdec.bin", "vx_codec");
    int target = select_build(soc, release(os), major, minor, micro,
        marker("/usr/lib/gstreamer-1.0/libgstlxvideodec.so", "shvc-layer"),
        vx, alt);
    if (!target) return 0;
    /* Never reuse a process-cached decoder form if the evidence changed. */
    int form = target == 1 ? 1 : (vx == 1 || alt == 1) ? 3 : 2;
    int expected = 0;
    if (!__atomic_compare_exchange_n(&detector_form, &expected, form, 0,
                                     __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE) && expected != form) return 0;
    return target;
}

/* The .46 C1/G1 build reads this on first use and otherwise assumes two.
 * The path is fixed in the plugin and /tmp is shared, so another Luge app ID,
 * running as another user, may own the file. Its owner makes it readable. Anyone
 * else accepts only the exact count, in a file nobody but its owner can change.
 * Never overwrite a foreign or conflicting file in shared temporary storage. */
static int spare_count(void) {
    if (mkdir(FEL_DIR, 0755) && errno != EEXIST) return 0;
    struct stat st;
    if (lstat(FEL_DIR, &st) || !S_ISDIR(st.st_mode) || (st.st_mode & 0022)) return 0;
    int fd;
    if (st.st_uid == geteuid() && (st.st_mode & 0055) != 0055) {
        /* An older build made it private. */
        fd = open(FEL_DIR, O_RDONLY | O_DIRECTORY | O_NOFOLLOW);
        if (fd < 0) return 0;
        int shared = !fchmod(fd, 0755);
        close(fd);
        if (!shared) return 0;
    }
    fd = open(FEL_DIR "/fel", O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0644);
    if (fd >= 0) {
        int ok = write(fd, "4\n", 2) == 2 && !fchmod(fd, 0644);
        return !close(fd) && ok;
    }
    if (errno != EEXIST && errno != EACCES) return 0;
    fd = open(FEL_DIR "/fel", O_RDONLY | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) return 0;
    char buf[3];
    int ok = !fstat(fd, &st) && S_ISREG(st.st_mode) &&
             !(st.st_mode & 0022) && st.st_nlink == 1 && read(fd, buf, sizeof buf) == 2 &&
             !memcmp(buf, "4\n", 2) && (st.st_uid != geteuid() || !fchmod(fd, 0644));
    close(fd);
    return ok;
}

/* One immutable, retained factory per process. A registry name alone may
 * belong to an entirely different file. Never make the bin by global name. */
static void *factory;
static void *(*create)(void *, const char *);
static void *(*pad)(void *, const char *);
static void (*unref)(void *);
static int build;
static int preflight;
static char path[1024];
static struct stat packaged;

static int same_file(void) {
    struct stat now;
    return !lstat(path, &now) && S_ISREG(now.st_mode) && now.st_dev == packaged.st_dev &&
           now.st_ino == packaged.st_ino && now.st_size == packaged.st_size &&
           now.st_mtime == packaged.st_mtime;
}
static pthread_once_t once = PTHREAD_ONCE_INIT;

/* Public GStreamer 1.x pad probe ABI. Keep GstPadProbeInfo, buffers and
 * objects opaque. No decoder writes, bin searches or private bin fields. */
typedef int (*ObserveFn)(void *, void *, void *);
enum { DROP_BUFFER = 0, PASS_BUFFER = 1, BUFFER_MASK = 1 << 4, LIST_MASK = 1 << 5 };
static unsigned long (*add_probe)(void *, int, ObserveFn, void *, void (*)(void *));
static void *(*probe_buffer)(void *);
static size_t (*buffer_size)(void *);
static size_t (*extract_bytes)(void *, size_t, void *, size_t);
static void *(*structure)(void *, unsigned);
static int (*get_int)(void *, const char *, int *);
static const char *(*get_string)(void *, const char *);
static void (*mini_unref)(void *);
static void *(*peer_pad)(void *);
static void *(*parent_element)(void *);
/* GValue public storage: GType and two unions each holding up to a
 * guint64, double or pointer. Initialize as G_TYPE_STRING, never interpret
 * a decoder property's unverified value as a char pointer. */
typedef struct { size_t type; union { uint64_t n; double d; void *p; } data[2]; } FelValue;
static FelValue *(*value_init)(FelValue *, size_t);
static void (*read_property)(void *, const char *, FelValue *);
static const char *(*value_string)(const FelValue *);
static void (*value_unset)(FelValue *);

/* GStreamer 1.x exports the event type as the public GstEvent.type field
 * following its GstMiniObject. These are public ABI prefixes only. No
 * Starfish, plugin or decoder layouts. Check the event offset with an EOS
 * object from the loaded library before admitting a stream. */
typedef struct {
    size_t type;
    int refs, lockstate;
    unsigned flags;
    void (*copy)(void), (*dispose)(void), (*release)(void);
    unsigned reserved;
    void *reserved_ptr;
} FelMini;
typedef struct { FelMini mini; unsigned type; } FelEvent;
typedef struct { void *klass; const char *name; unsigned flags; size_t value_type; } FelParam;
static void *(*probe_event)(void *);
static void *(*new_eos)(void);
static const char *(*event_name)(unsigned);
static void (*parse_caps)(void *, void **);
static void *(*ghost_target)(void *);
static size_t (*ghost_type)(void);
static int (*is_instance)(void *, size_t);
static void *(*get_data)(void *, const char *);
static void *(*find_property)(void *, const char *);
static void *(*element_factory)(void *);
static void *(*feature_plugin)(void *);
static const char *(*plugin_path)(void *);
static void (*free_name)(void *);
static char *(*feature_name)(void *);

static const char *event_kind(void *event) {
    unsigned type;
    if (!event) return NULL;
    memcpy(&type, (char *)event + offsetof(FelEvent, type), sizeof type);
    return event_name(type);
}

static int bind_observer(void) {
#define FEL_BIND(slot, symbol) do { slot = dlsym(RTLD_NEXT, #symbol); if (!slot) return 0; } while (0)
    FEL_BIND(add_probe, gst_pad_add_probe);
    FEL_BIND(probe_buffer, gst_pad_probe_info_get_buffer);
    FEL_BIND(probe_event, gst_pad_probe_info_get_event);
    FEL_BIND(new_eos, gst_event_new_eos);
    FEL_BIND(event_name, gst_event_type_get_name);
    FEL_BIND(parse_caps, gst_event_parse_caps);
    FEL_BIND(buffer_size, gst_buffer_get_size);
    FEL_BIND(extract_bytes, gst_buffer_extract);
    FEL_BIND(structure, gst_caps_get_structure);
    FEL_BIND(get_int, gst_structure_get_int);
    FEL_BIND(get_string, gst_structure_get_string);
    FEL_BIND(mini_unref, gst_mini_object_unref);
    FEL_BIND(peer_pad, gst_pad_get_peer);
    FEL_BIND(parent_element, gst_pad_get_parent_element);
    FEL_BIND(ghost_target, gst_ghost_pad_get_target);
    FEL_BIND(ghost_type, gst_ghost_pad_get_type);
    FEL_BIND(is_instance, g_type_check_instance_is_a);
    FEL_BIND(get_data, g_object_get_data);
    FEL_BIND(find_property, g_object_class_find_property);
    FEL_BIND(element_factory, gst_element_get_factory);
    FEL_BIND(feature_plugin, gst_plugin_feature_get_plugin);
    FEL_BIND(plugin_path, gst_plugin_get_filename);
    FEL_BIND(free_name, g_free);
    FEL_BIND(feature_name, gst_object_get_name);
    FEL_BIND(value_init, g_value_init);
    FEL_BIND(read_property, g_object_get_property);
    FEL_BIND(value_string, g_value_get_string);
    FEL_BIND(value_unset, g_value_unset);
#undef FEL_BIND
    void *sample = new_eos();
    const char *kind = event_kind(sample);
    int ok = kind && !strcmp(kind, "eos");
    if (sample) mini_unref(sample);
    return ok;
}

static int marker_clear(void) {
    return access("/run/dts25/home/dts25/dv-l5-full", F_OK) != 0;
}

/* Return -1 for unavailable, 0 for contradicted, 1 for verified. The
 * converter sets shvc-layer only. Do not query absent/write-only values. */
static int layer_is(void *decoder, const char *name, const char *wanted) {
    void *klass;
    memcpy(&klass, decoder, sizeof klass); /* GTypeInstance.g_class */
    void *spec = find_property(klass, name);
    if (!spec) return -1;
    FelParam property;
    memcpy(&property, spec, sizeof property);
    if (!(property.flags & 1u) || property.value_type != (16u << 2)) return -1;
    FelValue v = {0};
    if (!value_init(&v, property.value_type)) return -1;
    read_property(decoder, name, &v);
    const char *actual = value_string(&v);
    int result = actual ? !strcmp(actual, wanted) : -1;
    value_unset(&v);
    return result;
}

/* Follow just this branch. Only transparent core elements with a unique
 * known src and sink are traversed. Never search a bin for a sibling LX. */
static void *linked_lx(void *src) {
    void *peer = peer_pad(src);
    for (unsigned hop = 0; peer && hop < 16; ++hop) {
        if (is_instance(peer, ghost_type())) {
            void *target = ghost_target(peer);
            unref(peer);
            peer = target;
            continue;
        }
        void *element = parent_element(peer);
        unref(peer);
        if (!element) return NULL;
        void *f = element_factory(element);
        void *plugin = f ? feature_plugin(f) : NULL;
        const char *file = plugin ? plugin_path(plugin) : NULL;
        int lx = file && !strcmp(file, "/usr/lib/gstreamer-1.0/libgstlxvideodec.so");
        int core = file && !strcmp(file, "/usr/lib/gstreamer-1.0/libgstcoreelements.so");
        if (plugin) unref(plugin);
        if (lx) return element;
        char *name = core ? feature_name(f) : NULL;
        int pass = name && (!strcmp(name, "queue") || !strcmp(name, "queue2") ||
                            !strcmp(name, "identity") || !strcmp(name, "capsfilter"));
        free_name(name);
        void *next = pass ? pad(element, "src") : NULL;
        unref(element);
        if (!next) return NULL;
        peer = peer_pad(next);
        unref(next);
    }
    if (peer) unref(peer);
    return NULL;
}

/* Profile 8 here is both layers in one stream. Profile 7 means the plugin found no
 * full enhancement layer (a minimal one, for example). The app then plays the
 * film as 8.1, which carries its dynamic metadata over. */
static int negotiated(void *event) {
    void *caps = NULL;
    parse_caps(event, &caps);
    void *s = caps ? structure(caps, 0) : NULL;
    int profile = 0;
    const char *format = s ? get_string(s, "stream-format") : NULL;
    const char *alignment = s ? get_string(s, "alignment") : NULL;
    if (!format || strcmp(format, "byte-stream") || !alignment || strcmp(alignment, "au")
        || !get_int(s, "dolby-vision-profile", &profile)) return 0;
    if (profile == 7) __atomic_store_n(&outcome, 2, __ATOMIC_RELEASE);
    return profile == 8;
}

static void *converter(void *src) {
    if (!is_instance(src, ghost_type())) return NULL;
    void *target = ghost_target(src);
    if (!target) return NULL;
    void *conv = parent_element(target);
    unref(target);
    return conv;
}

static int full_frame_off(void *src) {
    void *conv = converter(src);
    if (!conv) return 0;
    int ok = !get_data(conv, "dts-restore-dv-l5-full");
    unref(conv);
    return ok && marker_clear();
}

/* Recognize make_picture output in both pinned felshvc.c versions. An
 * RPU prefix is evidence of framing only, never a metadata integrity check.
 * Advance in fixed chunks with seven bytes of lookahead across boundaries.
 * End the scan at the RPU header even for large escaped metadata. */
enum Picture { INVALID = -1, OTHER, PAIR, COPY };
static enum Picture picture(void *buffer) {
    unsigned char bytes[512 + 7];
    size_t size = buffer_size(buffer);
    unsigned stage = 0;
    for (size_t offset = 0; size - offset >= 8; ) {
        size_t n = size - offset;
        if (n > sizeof bytes) n = sizeof bytes;
        if (extract_bytes(buffer, offset, bytes, n) != n) return INVALID;
        for (size_t i = 0; i + 8 <= n; ++i) {
            if (bytes[i] || bytes[i+1] || bytes[i+2] || bytes[i+3] != 1) continue;
            const unsigned char *h = bytes + i + 4;
            if ((h[0] & 0x81) || !(h[1] & 7)) return OTHER;
            unsigned type = h[0] >> 1, layer = h[1] >> 3;
            if (!stage && type == 36) continue;
            if (!stage) {
                if (type != 35 || layer || h[2] != 0x50) return OTHER;
            } else if (stage < 3) {
                if (type != 0 && type != 6 && type != 8) return OTHER;
                unsigned bits = (unsigned)h[2] << 8 | h[3];
                if (stage == 1 && layer == 1 && (bits & 0xfffe) == 0x82a4) return COPY;
                if (stage == 1 && (layer || (bits & 0xfffe) != 0x8294)) return OTHER;
                if (stage == 2 && (layer != 1 || (bits & 0xfff8) != 0x82a8)) return OTHER;
            } else return type == 62 && !layer ? PAIR : INVALID;
            ++stage;
        }
        offset += n - 7;
    }
    return stage == 3 ? INVALID : OTHER;
}

/* Serialize the observations, never a GStreamer call. Each Load has a
 * unique token. Segment changes invalidate lookups already in progress. */
static pthread_mutex_t observation = PTHREAD_MUTEX_INITIALIZER;
static uintptr_t generation, window;
static int caps_ok, segment, awaiting_flush, drained, requested, paired;
static unsigned inputs, outputs;
static void *verified_decoder; /* owns one reference, never a borrowed address */
static uintptr_t verified_window;
enum { EVENT_MASK = 1 << 6, FLUSH_MASK = 1 << 8, INPUT_LIMIT = 128, OUTPUT_LIMIT = 256 };

static void reset_window(void) {
    ++window;
    inputs = outputs = 0;
    paired = drained = segment = 0;
}

static int live(void *token) {
    return status() == INSTALLED && generation == (uintptr_t)token;
}

static int observe_event(void *src, void *info, void *token) {
    void *event = probe_event(info);
    const char *name = event_kind(event);
    int caps = name && !strcmp(name, "caps");
    int valid = name && (!caps || (negotiated(event) && full_frame_off(src)));
    pthread_mutex_lock(&observation);
    /* Never obstruct native teardown after a refusal or retirement. */
    if (!live(token)) valid = name && (!strcmp(name, "flush-start") || !strcmp(name, "flush-stop"));
    else if (!valid) refuse(plx_fel_outcome() == 2 ? "no full enhancement layer" : "output format");
    else if (!strcmp(name, "flush-start")) {
        reset_window();
        requested = 0;
        awaiting_flush = 1;
    } else if (!strcmp(name, "flush-stop")) {
        reset_window();
        awaiting_flush = 0;
    } else if (awaiting_flush) {
        /* Queued old segment, EOS or data can't reopen the new window. */
        valid = 0;
    } else if (!strcmp(name, "stream-start")) {
        reset_window();
        caps_ok = 0;
    } else if (caps) {
        ++window;
        caps_ok = 1;
        paired = 0;
    } else if (!strcmp(name, "segment")) {
        reset_window();
        segment = 1;
    } else if (!strcmp(name, "eos")) {
        if (!segment || !caps_ok || !paired) {
            refuse("ended without a picture");
            valid = 0;
        } else drained = 1;
    }
    pthread_mutex_unlock(&observation);
    return valid ? PASS_BUFFER : DROP_BUFFER;
}

/* Probe the converter input itself. This caps event is immediately before
 * the plugin samples its setting. Also check its cached public object data
 * when the outgoing caps arrive, even if the file disappeared meanwhile. */
static int observe_input_event(void *sink, void *info, void *token) {
    (void)sink;
    const char *name = event_kind(probe_event(info));
    int ok = name && (strcmp(name, "caps") || (marker_clear() && detect() == build));
    pthread_mutex_lock(&observation);
    if (!live(token)) ok = name && strcmp(name, "caps");
    else if (!ok) refuse("decoder changed");
    pthread_mutex_unlock(&observation);
    return ok ? PASS_BUFFER : DROP_BUFFER;
}

/* Count only actual converter input, not Feed submissions or BufferFull.
 * During startup the converter can hold the segment until it gets a pair. */
static int observe_input(void *sink, void *info, void *token) {
    (void)sink;
    (void)info;
    pthread_mutex_lock(&observation);
    int ok = live(token) && !awaiting_flush;
    if (ok && ++inputs > INPUT_LIMIT) {
        refuse("no output");
        ok = 0;
    }
    pthread_mutex_unlock(&observation);
    return ok ? PASS_BUFFER : DROP_BUFFER;
}

static int observe_output(void *src, void *info, void *token) {
    pthread_mutex_lock(&observation);
    uintptr_t started = window;
    int ok = live(token) && !awaiting_flush && segment && caps_ok && !drained;
    if (!ok && live(token) && !awaiting_flush && segment) refuse("output order");
    pthread_mutex_unlock(&observation);
    if (!ok) return DROP_BUFFER;

    void *buffer = info ? probe_buffer(info) : NULL;
    enum Picture kind = buffer ? picture(buffer) : INVALID;
    void *decoder = NULL, *old = NULL;
    ok = kind != INVALID && marker_clear();
    if (ok && kind == PAIR) {
        decoder = linked_lx(src);
        pthread_mutex_lock(&observation);
        int known = decoder && decoder == verified_decoder && verified_window == started;
        pthread_mutex_unlock(&observation);
        /* Only the first generated pair on a new branch or segment invokes
         * vendor getters. A weakly identified or unreadable LX is unsupported. */
        ok = known || (decoder && layer_is(decoder, "shvc-layer", "el") == 1 &&
                       layer_is(decoder, "dolby-vision-layer", "bl") == 1);
    }
    pthread_mutex_lock(&observation);
    if (!live(token) || started != window) ok = 0;
    else if (!ok || (kind != PAIR && ++outputs > OUTPUT_LIMIT)) {
        refuse(kind == INVALID ? "picture framing" : ok ? "no layer pair" : "decoder layers");
        ok = 0;
    } else if (kind == PAIR) {
        old = verified_decoder;
        verified_decoder = decoder;
        decoder = NULL;
        verified_window = started;
        paired = 1;
        inputs = outputs = 0;
        __atomic_store_n(&outcome, 1, __ATOMIC_RELEASE);
    } else if (kind == COPY) paired = 0;
    pthread_mutex_unlock(&observation);
    if (old) unref(old);
    if (decoder) unref(decoder);
    return ok ? PASS_BUFFER : DROP_BUFFER;
}

static int unexpected_list(void *src, void *info, void *token) {
    (void)info;
    return observe_output(src, NULL, token);
}

static int attach_observer(void *src) {
    pthread_mutex_lock(&observation);
    void *token = (void *)generation;
    pthread_mutex_unlock(&observation);
    void *conv = converter(src);
    void *sink = conv ? pad(conv, "sink") : NULL;
    if (conv) unref(conv);
    if (!sink) return 0;
    int ok = add_probe(sink, EVENT_MASK, observe_input_event, token, NULL) &&
             add_probe(sink, BUFFER_MASK, observe_input, token, NULL) &&
             add_probe(src, EVENT_MASK | FLUSH_MASK, observe_event, token, NULL) &&
             add_probe(src, BUFFER_MASK, observe_output, token, NULL) &&
             add_probe(src, LIST_MASK, unexpected_list, token, NULL);
    unref(sink);
    return ok;
}

/* Start the fence BEFORE the native verb, which can deliver all its events
 * synchronously. A rejected request that emitted no events keeps old proof. */
uintptr_t plx_fel_seek_begin(void) {
    pthread_mutex_lock(&observation);
    uintptr_t ticket = 0;
    if (status() == INSTALLED && !awaiting_flush) {
        awaiting_flush = 1;
        ticket = ++window;
    }
    pthread_mutex_unlock(&observation);
    return ticket;
}

void plx_fel_seek_end(uintptr_t ticket, int ok) {
    pthread_mutex_lock(&observation);
    if (ticket && ticket == window) {
        if (!ok) awaiting_flush = 0;
        else requested = 0;
    }
    pthread_mutex_unlock(&observation);
}

int plx_fel_progress(int video, char result, int eos) {
    (void)video;
    pthread_mutex_lock(&observation);
    if (status() == INSTALLED) {
        if (result == 'e') refuse("decoder rejected data");
        else if (eos) requested = 1; /* downstream EOS may already have arrived */
    }
    int ok = !plx_fel_failed();
    pthread_mutex_unlock(&observation);
    return ok;
}

int plx_fel_draining(void) {
    pthread_mutex_lock(&observation);
    int pending = status() == INSTALLED && requested && !drained;
    pthread_mutex_unlock(&observation);
    return pending;
}

static void *make_parser(const char *name) {
    void *element = create(factory, name);
    if (!element) return NULL;
    /* dovi_fel_parse_init can return a padless bin without its inner parser. */
    void *sink = pad(element, "sink"), *src = pad(element, "src");
    int observed = sink && src && (!name || attach_observer(src));
    if (sink) unref(sink);
    if (src) unref(src);
    if (observed) return element;
    unref(element);
    return NULL;
}

static int belongs_to_bundle(const char *actual, void *plugin, void *source) {
    return actual && !strcmp(actual, path) && plugin && source == plugin;
}

/* Only fixed stage names. A failed preflight is not a pipeline failure
 * and must not set or reset the load latch. */
static int unavailable(const char *stage) {
    if (elogf) {
        fprintf(elogf, "fel: Profile 7 preflight unavailable (%s)\n", stage);
        fflush(elogf);
    }
    return 0;
}

static void prepare(void) {
    int target = detect();
    if (!target) { unavailable("hardware or firmware"); return; }
    ssize_t n = readlink("/proc/self/exe", path, sizeof path);
    if (n <= 0 || (size_t)n >= sizeof path) { unavailable("executable"); return; }
    path[n] = 0;
    char *base = strrchr(path, '/');
    if (!base) { unavailable("bundle directory"); return; }
    ++base;
    const char *file = target == 1 ? FEL_PLUGIN : "fel/gst124/" FEL_PLUGIN;
    if (strlen(file) >= sizeof path - (size_t)(base-path)) { unavailable("bundle path"); return; }
    strcpy(base, file);
    char *resolved = realpath(path, NULL);
    int exact = resolved && !strcmp(resolved, path);
    free(resolved);
    if (!exact || lstat(path, &packaged) || !S_ISREG(packaged.st_mode) || !packaged.st_size) { unavailable("bundle file"); return; }

    int (*init)(int *, char ***, void **) = dlsym(RTLD_NEXT, "gst_init_check");
    void *(*load)(const char *, void **) = dlsym(RTLD_NEXT, "gst_plugin_load_file");
    const char *(*filename)(void *) = dlsym(RTLD_NEXT, "gst_plugin_get_filename");
    void *(*find)(const char *) = dlsym(RTLD_NEXT, "gst_element_factory_find");
    void *(*owner)(void *) = dlsym(RTLD_NEXT, "gst_plugin_feature_get_plugin");
    create = dlsym(RTLD_NEXT, "gst_element_factory_create");
    pad = dlsym(RTLD_NEXT, "gst_element_get_static_pad");
    unref = dlsym(RTLD_NEXT, "gst_object_unref");
    if (!init || !load || !filename || !find || !owner || !create || !pad || !unref ||
        !init(NULL, NULL, NULL)) { unavailable("GStreamer runtime"); return; }
    if (!bind_observer()) { unavailable("observer"); return; }
    if (target == 1 && !spare_count()) { unavailable("spare count"); return; }
    void *plugin = load(path, NULL);
    if (!plugin) { unavailable("plugin load"); return; }
    const char *actual = filename(plugin);
    factory = find("dovifelparse");
    void *source = factory ? owner(factory) : NULL;
    if (belongs_to_bundle(actual, plugin, source)) {
        void *probe = make_parser(NULL);
        if (probe) {
            unref(probe);
            build = target;
        } else unavailable("parser pads");
    } else unavailable("plugin ownership or factory");
    if (source) unref(source);
    if (!build && factory) { unref(factory); factory = NULL; }
    unref(plugin);
}

int plx_fel_ready(void) {
    if (plx_fel_failed()) return 0;
    if (!marker_clear()) return unavailable("conflicting decoder marker");
    if (pthread_once(&once, prepare)) return unavailable("initialization");
    if (build && !same_file()) {
        if (status() != OFF) refuse("bundled file changed");
        return unavailable("bundle identity");
    }
    if (build && !plx_fel_failed()) __atomic_store_n(&preflight, 1, __ATOMIC_RELEASE);
    return plx_fel_failed() ? 0 : build;
}

/* A failure belongs to the film that had it. The app calls this when the viewer
 * starts another title, never for a retry of the same play. A stale parser is
 * already retired by its generation, so clearing the latch cannot revive it. */
void plx_fel_rearm(void) {
    pthread_mutex_lock(&observation);
    __atomic_store_n(&outcome, 0, __ATOMIC_RELEASE);
    int expected = FAILED;
    if (__atomic_compare_exchange_n(&pipeline, &expected, OFF, 0,
                                    __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) ++generation;
    pthread_mutex_unlock(&observation);
}

/* sf_load serializes sessions. A failed P7 stays failed until the viewer starts
 * another title, a new non-P7 Load or process restart. */
static int profile7(const char *payload) {
    return payload && strstr(payload, "\"profileId\":7}") != NULL;
}

int plx_fel_check(const char *payload) {
    if (!profile7(payload)) {
        pthread_mutex_lock(&observation);
        set_status(OFF);
        pthread_mutex_unlock(&observation);
        return 1;
    }
    if (!__atomic_load_n(&preflight, __ATOMIC_ACQUIRE) ||
        !plx_fel_ready() || (build == 1 && !spare_count())) {
        refuse("preflight");
        return 0;
    }
    return 1;
}

/* Only the current Load owns a refusal. A retired parser cannot fail
 * a subsequent film while its native worker is still opening. */
static unsigned int observed_epoch;
int plx_fel_admit(const char *payload, unsigned int epoch) {
    int accepted = plx_fel_check(payload);
    pthread_mutex_lock(&observation);
    observed_epoch = epoch;
    pthread_mutex_unlock(&observation);
    return accepted;
}

int plx_fel_poll(unsigned int epoch, int expired) {
    if (!epoch || status() == OFF) return 0;
    pthread_mutex_lock(&observation);
    int result = 0;
    if (observed_epoch == epoch) {
        /* An accepted seek can strand the old window if flush-stop is
         * missing. No input is admitted there, so the input count alone
         * cannot catch it. Use the same bounded wait as downstream EOS. */
        if (status() == INSTALLED && (awaiting_flush || (requested && !drained))) {
            if (expired) refuse("drain timed out");
            else result = 1;
        } else if (status() == INSTALLED && paired && segment && caps_ok && !awaiting_flush && !drained) {
            result = 2;
        }
        if (status() == FAILED) result = -1;
    }
    pthread_mutex_unlock(&observation);
    return result;
}

void plx_fel_arm(const char *payload) {
    if (profile7(payload)) {
        pthread_mutex_lock(&observation);
        ++generation;
        caps_ok = awaiting_flush = requested = 0;
        reset_window();
        pthread_mutex_unlock(&observation);
        int expected = OFF;
        if (!__atomic_compare_exchange_n(&pipeline, &expected, WAITING, 0,
                                         __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE))
            refuse("stale pipeline");
    }
}

int plx_fel_loaded(int ok) {
    int s = status();
    if (s == OFF) return ok;
    if (!ok || s != INSTALLED) {
        refuse("Load did not install parser");
        return 0;
    }
    /* Load only installs the observer. Evidence arrives on the streaming thread. */
    return 1;
}

void plx_fel_retire(void) {
    pthread_mutex_lock(&observation);
    ++generation;
    reset_window();
    void *old = verified_decoder;
    verified_decoder = NULL;
    int expected = INSTALLED;
    __atomic_compare_exchange_n(&pipeline, &expected, OFF, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE);
    pthread_mutex_unlock(&observation);
    if (old) unref(old);
}

__attribute__((visibility("default")))
void *gst_element_factory_make(const char *factory_name, const char *name) {
    if (factory_name && name && !strcmp(factory_name, "h265parse") && !strcmp(name, "h265-parse")) {
        int s = status();
        if (s == FAILED) return NULL;
        if (s != OFF) {
            if (s != WAITING) { refuse("unexpected parser replacement"); return NULL; }
            void *element = marker_clear() && detect() == build && same_file() ? make_parser(name) : NULL;
            if (!element) refuse("parser construction");
            else {
                int expected = WAITING;
                if (!__atomic_compare_exchange_n(&pipeline, &expected, INSTALLED, 0,
                                                 __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
                    unref(element);
                    refuse("concurrent parser replacement");
                    return NULL;
                }
                if (plx_fel_failed()) { unref(element); return NULL; }
            }
            return element;
        }
    }
    void *(*real)(const char *, const char *) = dlsym(RTLD_NEXT, "gst_element_factory_make");
    return real ? real(factory_name, name) : NULL;
}
