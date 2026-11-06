// A small C interface to Signalsmith Stretch (MIT) for the real-time pitch shifter in pitch.rs.
// Planar stereo buffers; one input frame in, one output frame out.
#include "signalsmith-stretch.h"
#include <cstddef>

extern "C" {

struct dsp_pitch {
    signalsmith::stretch::SignalsmithStretch<float> s;
};

dsp_pitch *dsp_pitch_new(float sample_rate) {
    auto *h = new dsp_pitch;
    h->s.presetDefault(2, sample_rate);
    return h;
}

void dsp_pitch_free(dsp_pitch *h) { delete h; }

void dsp_pitch_reset(dsp_pitch *h) { h->s.reset(); }

void dsp_pitch_set_semitones(dsp_pitch *h, float semitones) { h->s.setTransposeSemitones(semitones); }

void dsp_pitch_set_formant(dsp_pitch *h, float semitones, int compensate) { h->s.setFormantSemitones(semitones, compensate != 0); }

int dsp_pitch_input_latency(dsp_pitch *h) { return h->s.inputLatency(); }

int dsp_pitch_output_latency(dsp_pitch *h) { return h->s.outputLatency(); }

// in/out: two pointers to planar buffers of `frames` samples each.
void dsp_pitch_process(dsp_pitch *h, const float *const *in, float **out, int frames) {
    h->s.process(in, frames, out, frames);
}

} // extern "C"
