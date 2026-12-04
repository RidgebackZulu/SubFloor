#include "CPulse.h"

#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// The few declarations of <pulse/simple.h> used here, with their ABI values.
typedef struct pa_simple pa_simple;
typedef struct { int format; uint32_t rate; uint8_t channels; } pa_sample_spec;
typedef struct { uint32_t maxlength, tlength, prebuf, minreq, fragsize; } pa_buffer_attr;
enum { PA_STREAM_PLAYBACK = 1, PA_SAMPLE_FLOAT32LE = 5 };

typedef pa_simple *(*pa_simple_new_fn)(const char *, const char *, int, const char *, const char *,
                                        const pa_sample_spec *, const void *, const pa_buffer_attr *, int *);
typedef int (*pa_simple_write_fn)(pa_simple *, const void *, size_t, int *);
typedef int (*pa_simple_flush_fn)(pa_simple *, int *);
typedef void (*pa_simple_free_fn)(pa_simple *);
typedef const char *(*pa_strerror_fn)(int);

struct sf_pulse {
    pa_simple *stream;
    pa_simple_write_fn write;
    pa_simple_flush_fn flush;
    pa_simple_free_fn free;
};

static void *library(void) {
    static void *handle;
    if (!handle) handle = dlopen("libpulse-simple.so.0", RTLD_NOW | RTLD_LOCAL);
    return handle;
}

sf_pulse *sf_pulse_open(const char *app_name, const char *stream_name, unsigned rate, unsigned latency_ms,
                        char *error, size_t error_size) {
    void *lib = library();
    if (!lib) {
        snprintf(error, error_size, "libpulse-simple.so.0 not found (install libpulse; PipeWire serves it via pipewire-pulse)");
        return NULL;
    }
    pa_simple_new_fn open = (pa_simple_new_fn)dlsym(lib, "pa_simple_new");
    pa_strerror_fn strerror_ = (pa_strerror_fn)dlsym(dlopen("libpulse.so.0", RTLD_NOW | RTLD_LOCAL), "pa_strerror");
    struct sf_pulse *p = calloc(1, sizeof *p);
    if (!p) return NULL;
    p->write = (pa_simple_write_fn)dlsym(lib, "pa_simple_write");
    p->flush = (pa_simple_flush_fn)dlsym(lib, "pa_simple_flush");
    p->free = (pa_simple_free_fn)dlsym(lib, "pa_simple_free");
    if (!open || !p->write || !p->flush || !p->free) {
        snprintf(error, error_size, "libpulse-simple is missing symbols");
        free(p);
        return NULL;
    }
    pa_sample_spec spec = { PA_SAMPLE_FLOAT32LE, rate, 1 };
    uint32_t bytes = (uint32_t)((uint64_t)rate * latency_ms / 1000) * 4;
    pa_buffer_attr attr = { (uint32_t)-1, bytes, (uint32_t)-1, (uint32_t)-1, (uint32_t)-1 };
    int code = 0;
    p->stream = open(NULL, app_name, PA_STREAM_PLAYBACK, NULL, stream_name, &spec, NULL, &attr, &code);
    if (!p->stream) {
        snprintf(error, error_size, "Could not open the sound server: %s", strerror_ ? strerror_(code) : "error");
        free(p);
        return NULL;
    }
    return p;
}

int sf_pulse_write(sf_pulse *p, const float *samples, size_t count) {
    int code = 0;
    return p->write(p->stream, samples, count * sizeof(float), &code) < 0 ? (code ? code : -1) : 0;
}

void sf_pulse_flush(sf_pulse *p) {
    int code = 0;
    p->flush(p->stream, &code);
}

void sf_pulse_close(sf_pulse *p) {
    if (!p) return;
    p->free(p->stream);
    free(p);
}
