/* A stand-in for libsdrplay_api.so.3, for testing SubFloor's RSP code without an RSP.
 *
 * It offers one RSP1B (serial MOCK0001). While streaming it sends a full-scale tone at a fixed
 * antenna frequency (14.2 MHz), so after a retune the tone moves in the IQ exactly as it would
 * with a real radio; the first packet after a frequency update carries rfChanged = 1, as the API's
 * do. It sends gain-change events, and an overload event (and counts acknowledgements) when
 * MOCK_SDRPLAY_OVERLOAD is set. Built with the real header, so its layouts are the API's.
 */
#include <math.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <sdrplay_api.h>

#define TONE_HZ 14.2e6
#define PACKET 1008

static sdrplay_api_DevParamsT dev_params;
static sdrplay_api_RxChannelParamsT rx_a;
static sdrplay_api_DeviceParamsT params = { &dev_params, &rx_a, NULL };
static int handle_storage;
static sdrplay_api_CallbackFnsT cbs;
static void *cb_ctx;
static pthread_t thread;
static volatile int running;
static volatile int rf_changed;
static volatile double tuned_hz;
static volatile int overload_acks;
static double phase;
static pthread_mutex_t tune_lock = PTHREAD_MUTEX_INITIALIZER;

int mock_overload_acks(void) { return overload_acks; }

static void gain_event(void) {
    sdrplay_api_EventParamsT p;
    memset(&p, 0, sizeof p);
    p.gainParams.gRdB = rx_a.tunerParams.gain.gRdB;
    p.gainParams.lnaGRdB = rx_a.tunerParams.gain.LNAstate * 6;
    p.gainParams.currGain = 100.0 - rx_a.tunerParams.gain.gRdB - rx_a.tunerParams.gain.LNAstate * 6;
    cbs.EventCbFn(sdrplay_api_GainChange, sdrplay_api_Tuner_A, &p, cb_ctx);
}

static void *streamer(void *arg) {
    (void)arg;
    short xi[PACKET], xq[PACKET];
    unsigned int first = 0;
    int dec = rx_a.ctrlParams.decimation.enable ? rx_a.ctrlParams.decimation.decimationFactor : 1;
    double fs = dev_params.fsFreq.fsHz / dec;
    double packet_s = PACKET / fs;
    int sent_overload = 0;
    while (running) {
        /* The frequency and its "changed" mark are taken together, so the packet that carries
           rfChanged is the first one made at the new frequency. */
        pthread_mutex_lock(&tune_lock);
        double tuned = tuned_hz;
        int changed = rf_changed;
        rf_changed = 0;
        pthread_mutex_unlock(&tune_lock);
        double offset = TONE_HZ - tuned;
        double w = 2.0 * M_PI * offset / fs;
        for (int k = 0; k < PACKET; k++) {
            xi[k] = (short)(16000.0 * cos(phase));
            xq[k] = (short)(16000.0 * sin(phase));
            phase += w;
            if (phase > M_PI) phase -= 2.0 * M_PI;
            if (phase < -M_PI) phase += 2.0 * M_PI;
        }
        sdrplay_api_StreamCbParamsT p = { first, 0, changed, 0, PACKET };
        cbs.StreamACbFn(xi, xq, &p, PACKET, 0, cb_ctx);
        first += PACKET;
        if (!sent_overload && getenv("MOCK_SDRPLAY_OVERLOAD") && first > 20 * PACKET) {
            sdrplay_api_EventParamsT e;
            memset(&e, 0, sizeof e);
            e.powerOverloadParams.powerOverloadChangeType = sdrplay_api_Overload_Detected;
            cbs.EventCbFn(sdrplay_api_PowerOverloadChange, sdrplay_api_Tuner_A, &e, cb_ctx);
            sent_overload = 1;
        }
        usleep((useconds_t)(packet_s * 1e6));
    }
    return NULL;
}

sdrplay_api_ErrT sdrplay_api_Open(void) { return getenv("MOCK_SDRPLAY_NO_SERVICE") ? sdrplay_api_Fail : sdrplay_api_Success; }
sdrplay_api_ErrT sdrplay_api_Close(void) { return sdrplay_api_Success; }
sdrplay_api_ErrT sdrplay_api_ApiVersion(float *v) { *v = 3.15f; return sdrplay_api_Success; }
sdrplay_api_ErrT sdrplay_api_LockDeviceApi(void) { return sdrplay_api_Success; }
sdrplay_api_ErrT sdrplay_api_UnlockDeviceApi(void) { return sdrplay_api_Success; }
const char *sdrplay_api_GetErrorString(sdrplay_api_ErrT err) { (void)err; return "mock error"; }

sdrplay_api_ErrT sdrplay_api_GetDevices(sdrplay_api_DeviceT *d, unsigned int *n, unsigned int max) {
    if (getenv("MOCK_SDRPLAY_NO_DEVICE") || max < 1) { *n = 0; return sdrplay_api_Success; }
    memset(d, 0, sizeof *d);
    strcpy(d->SerNo, "MOCK0001");
    d->hwVer = SDRPLAY_RSP1B_ID;
    d->valid = 1;
    *n = 1;
    return sdrplay_api_Success;
}

sdrplay_api_ErrT sdrplay_api_SelectDevice(sdrplay_api_DeviceT *d) { d->dev = &handle_storage; return sdrplay_api_Success; }
sdrplay_api_ErrT sdrplay_api_ReleaseDevice(sdrplay_api_DeviceT *d) { (void)d; return sdrplay_api_Success; }

sdrplay_api_ErrT sdrplay_api_GetDeviceParams(HANDLE dev, sdrplay_api_DeviceParamsT **p) {
    (void)dev;
    dev_params.fsFreq.fsHz = 2e6;
    rx_a.tunerParams.rfFreq.rfHz = 200e6;
    rx_a.tunerParams.gain.gRdB = 50;
    *p = &params;
    return sdrplay_api_Success;
}

sdrplay_api_ErrT sdrplay_api_Init(HANDLE dev, sdrplay_api_CallbackFnsT *fns, void *ctx) {
    (void)dev;
    if (running) return sdrplay_api_AlreadyInitialised;
    cbs = *fns;
    cb_ctx = ctx;
    tuned_hz = rx_a.tunerParams.rfFreq.rfHz;
    running = 1;
    gain_event();
    pthread_create(&thread, NULL, streamer, NULL);
    return sdrplay_api_Success;
}

sdrplay_api_ErrT sdrplay_api_Uninit(HANDLE dev) {
    (void)dev;
    if (!running) return sdrplay_api_NotInitialised;
    running = 0;
    pthread_join(thread, NULL);
    return sdrplay_api_Success;
}

sdrplay_api_ErrT sdrplay_api_Update(HANDLE dev, sdrplay_api_TunerSelectT t, sdrplay_api_ReasonForUpdateT r, sdrplay_api_ReasonForUpdateExtension1T e) {
    (void)dev; (void)t; (void)e;
    if (r & sdrplay_api_Update_Ctrl_OverloadMsgAck) overload_acks++;
    if (r & sdrplay_api_Update_Tuner_Frf) {
        pthread_mutex_lock(&tune_lock);
        tuned_hz = rx_a.tunerParams.rfFreq.rfHz;
        rf_changed = 1;
        pthread_mutex_unlock(&tune_lock);
    }
    if (r & sdrplay_api_Update_Tuner_Gr) gain_event();
    return sdrplay_api_Success;
}
