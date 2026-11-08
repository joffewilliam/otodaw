// A small C interface to Signalsmith Stretch (MIT) for the real-time pitch shifter in pitch.rs.
// Planar stereo buffers; one input frame in, one output frame out.
#include "signalsmith-stretch.h"
#include <cstddef>

#ifdef DSP_COUNT_ALLOCS
// Test build only (feature `rt-check`): count C++ heap use while a thread is marked as audio code,
// so the allocation test also covers Signalsmith. Replaces the global operator new and delete.
#include <atomic>
#include <cstdlib>
#include <new>

static thread_local int dsp_rt_depth = 0;
static std::atomic<unsigned long long> dsp_cpp_allocs{0};
static std::atomic<unsigned long long> dsp_cpp_frees{0};

static void *dsp_counted_alloc(std::size_t n) {
    if (dsp_rt_depth > 0) dsp_cpp_allocs.fetch_add(1, std::memory_order_relaxed);
    void *p = std::malloc(n ? n : 1);
    if (!p) throw std::bad_alloc();
    return p;
}
static void dsp_counted_free(void *p) {
    if (p && dsp_rt_depth > 0) dsp_cpp_frees.fetch_add(1, std::memory_order_relaxed);
    std::free(p);
}
void *operator new(std::size_t n) { return dsp_counted_alloc(n); }
void *operator new[](std::size_t n) { return dsp_counted_alloc(n); }
void operator delete(void *p) noexcept { dsp_counted_free(p); }
void operator delete[](void *p) noexcept { dsp_counted_free(p); }
void operator delete(void *p, std::size_t) noexcept { dsp_counted_free(p); }
void operator delete[](void *p, std::size_t) noexcept { dsp_counted_free(p); }

extern "C" {
void dsp_cpp_rt_enter() { dsp_rt_depth++; }
void dsp_cpp_rt_leave() { dsp_rt_depth--; }
unsigned long long dsp_cpp_alloc_count() { return dsp_cpp_allocs.load(); }
unsigned long long dsp_cpp_free_count() { return dsp_cpp_frees.load(); }
// for the test that proves the counter sees C++ heap use
void dsp_cpp_test_alloc() { volatile char *p = new char[100]; p[0] = 1; delete[] const_cast<char *>(p); }
}
#endif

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

// base_hz: the rough fundamental the formant envelope is smoothed over (0: the stretcher guesses it).
void dsp_pitch_set_formant_base(dsp_pitch *h, float base_hz, float sample_rate) { h->s.setFormantBase(base_hz / sample_rate); }

int dsp_pitch_input_latency(dsp_pitch *h) { return h->s.inputLatency(); }

int dsp_pitch_output_latency(dsp_pitch *h) { return h->s.outputLatency(); }

// in/out: two pointers to planar buffers of `frames` samples each.
void dsp_pitch_process(dsp_pitch *h, const float *const *in, float **out, int frames) {
    h->s.process(in, frames, out, frames);
}

} // extern "C"
