// Speaker output on Linux through PulseAudio's simple API, which PipeWire (Omarchy's sound server)
// serves through pipewire-pulse. libpulse-simple is loaded with dlopen when the output first opens, so
// SubFloor builds without audio headers and still runs, silently, where the library is missing.
#ifndef SUBFLOOR_CPULSE_H
#define SUBFLOOR_CPULSE_H

#include <stddef.h>

#pragma clang assume_nonnull begin

typedef struct sf_pulse sf_pulse;

/// Opens a mono float32 playback stream at `rate` Hz, `latency_ms` of buffering. NULL on failure, with
/// the reason in `error` (`error_size` bytes).
sf_pulse *_Nullable sf_pulse_open(const char *app_name, const char *stream_name, unsigned rate,
                                  unsigned latency_ms, char *error, size_t error_size);
/// Blocks until the samples are queued. 0 on success.
int sf_pulse_write(sf_pulse *p, const float *samples, size_t count);
/// Drops what is queued (after a stop).
void sf_pulse_flush(sf_pulse *p);
void sf_pulse_close(sf_pulse *_Nullable p);

#pragma clang assume_nonnull end

#endif
