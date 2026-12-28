/* fel.c: keeps a Dolby Vision Profile 7 film's full enhancement layer (FEL) on webOS 6.
 * Licensed under GPL-3.0-or-later; see LICENSE at the repository root.
 *
 * LG's libpf builds the Feed pipeline inside this process and makes the video parser with
 * gst_element_factory_make("h265parse", "h265-parse") through an ordinary dynamic symbol, so the
 * executable's own exported definition gets the call first (the mechanism src/kadp_feed.c uses for
 * KADP_AUDIO_FeedRenderer). For a Load that declares profileId 7 it answers with `dovifelparse`,
 * DTS Enabler's parser, which turns the two layers into the form LG's decoder takes.
 *
 * The plugin is loaded by file name from beside the executable: a sideloaded app's jail shows
 * neither LG's plugin registry nor DTS Enabler's folder in /run. Two paths inside that copy are
 * pointed at FEL_DIR in /tmp, which the jail does share (native-player/build/package.sh).
 */
#include <dlfcn.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define FEL_DIR "/tmp/plfel"
#define FEL_PLUGIN "libgstdovifel.so"

extern FILE *elogf;
extern void plx_fel_arm(const char *payload);
extern void *gst_element_factory_make(const char *factory, const char *name);

static int g_armed;

static void say(const char *what, const char *detail) {
    if (!elogf) return;
    fprintf(elogf, "fel: %s%s%s\n", what, detail ? ": " : "", detail ? detail : "");
    fflush(elogf);
}

/* Called with each Load's payload, before LG builds the pipeline for it. */
void plx_fel_arm(const char *payload) {
    int on = payload && strstr(payload, "\"profileId\":7}") != NULL;
    __atomic_store_n(&g_armed, on, __ATOMIC_RELEASE);
    if (on) say("Load declares Profile 7, both layers are fed", NULL);
}

/* How many picture buffers LG's decoder adds to each layer: 4 on the C1 the plugin was tested on.
 * DTS Enabler's boot script leaves the same number in /run/dts25/fel. An existing file wins, so
 * another value can be tried without a new package. */
static void leave_spare_count(void) {
    if (mkdir(FEL_DIR, 0755) != 0 && errno != EEXIST) return;
    FILE *f = fopen(FEL_DIR "/fel", "wx");
    if (!f) return;
    fputs("4\n", f);
    fclose(f);
}

static int plugin_ready(void) {
    static int state; /* 0 not tried, 1 ready, -1 failed */
    if (state) return state > 0;
    state = -1;
    void *(*find)(const char *) = (void *(*)(const char *))dlsym(RTLD_NEXT, "gst_element_factory_find");
    void *(*load)(const char *, void **) = (void *(*)(const char *, void **))dlsym(RTLD_NEXT, "gst_plugin_load_file");
    if (!find || !load) { say("GStreamer isn't loaded", NULL); return 0; }
    char path[512];
    ssize_t n = readlink("/proc/self/exe", path, sizeof path - sizeof FEL_PLUGIN - 1);
    if (n <= 0) { say("own path unknown", NULL); return 0; }
    path[n] = 0;
    char *slash = strrchr(path, '/');
    if (!slash) return 0;
    strcpy(slash + 1, FEL_PLUGIN);
    leave_spare_count();
    struct error { unsigned domain; int code; char *message; } *error = NULL; /* GError */
    if (!load(path, (void **)&error)) { say("plugin refused", error ? error->message : path); return 0; }
    if (!find("dovifelparse")) { say("the plugin has no dovifelparse", NULL); return 0; }
    state = 1;
    say("plugin loaded", path);
    return 1;
}

__attribute__((visibility("default")))
void *gst_element_factory_make(const char *factory, const char *name) {
    static void *(*real)(const char *, const char *);
    if (!real) real = (void *(*)(const char *, const char *))dlsym(RTLD_NEXT, "gst_element_factory_make");
    if (!real) return NULL;
    /* Only LG's own request: the plugin makes an unnamed h265parse for itself. */
    if (__atomic_load_n(&g_armed, __ATOMIC_ACQUIRE) && factory && name &&
        !strcmp(factory, "h265parse") && !strcmp(name, "h265-parse")) {
        void *e = plugin_ready() ? real("dovifelparse", name) : NULL;
        say(e ? "dovifelparse is in the pipeline" : "NOT KEPT, LG's own parser is used", NULL);
        if (e) return e;
    }
    return real(factory, name);
}
