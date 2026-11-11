// A small C interface to Signalsmith Stretch for the engine's stretch.rs (planar buffers).
#include "signalsmith-stretch.h"
#include <cstddef>

extern "C" {

struct engine_stretch {
    // a fixed seed: above 2x the library randomises phases, and the same input must give the same audio
    signalsmith::stretch::SignalsmithStretch<float> s{20241108};
};

engine_stretch *engine_stretch_new(int channels, float sample_rate) {
    auto *h = new engine_stretch;
    // the default preset's block (0.12 s) with twice its overlap (an interval of 0.015 s, not
    // 0.03): a steady tone stretched 1.5x keeps everything else 115 dB down instead of 50, for
    // about 1.6 times the work
    h->s.configure(channels, int(sample_rate * 0.12f), int(sample_rate * 0.015f));
    return h;
}

void engine_stretch_free(engine_stretch *h) { delete h; }

void engine_stretch_transpose(engine_stretch *h, float factor) { h->s.setTransposeFactor(factor); }

int engine_stretch_input_latency(engine_stretch *h) { return h->s.inputLatency(); }

int engine_stretch_output_latency(engine_stretch *h) { return h->s.outputLatency(); }

void engine_stretch_seek(engine_stretch *h, const float *const *in, int in_frames, double rate) { h->s.seek(in, in_frames, rate); }

void engine_stretch_process(engine_stretch *h, const float *const *in, int in_frames, float **out, int out_frames) {
    h->s.process(in, in_frames, out, out_frames);
}

// in/out: arrays of `channels` pointers to planar buffers.
int engine_stretch_exact(engine_stretch *h, const float *const *in, int in_frames, float **out, int out_frames) {
    return h->s.exact(in, in_frames, out, out_frames) ? 1 : 0;
}

} // extern "C"
