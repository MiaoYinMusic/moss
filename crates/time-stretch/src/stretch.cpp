//! Wrap Signalsmith time stretching for Rust.

#include "signalsmith-stretch.h"

using Stretch = signalsmith::stretch::SignalsmithStretch<float>;

// The lookahead can run past either a short file or the last real block.
struct Input {
    const float *data;
    size_t frames;
    struct Channel {
        const Input &input;
        int channel;
        float operator[](size_t i) const {
            if (i >= input.frames) return 0;
            float x = input.data[2*i + channel];
            return std::isfinite(x) ? x : 0;
        }
    };
    Channel operator[](int c) const { return {*this, c}; }
};

struct Output {
    float *data;
    struct Channel {
        float *data;
        float &operator[](int i) { return data[2*i]; }
    };
    Channel operator[](int c) { return {data + c}; }
};

extern "C" Stretch *moss_seek(const float *data, size_t frames, double speed, float semitones, int *ahead) noexcept {
    // Use the same phase choices on every machine, including at very slow speeds.
    Stretch *s = nullptr;
    try {
        s = new Stretch(42);
        s->configure(2, 4096, 512);
        if (semitones != 0) {
            s->setTransposeSemitones(semitones);
            s->setFormantFactor(1, true);
        }
        *ahead = s->outputSeekLength(speed);
        s->outputSeek(Input{data, frames}, *ahead);
        return s;
    } catch (...) {
        delete s;
        return nullptr;
    }
}

extern "C" bool moss_process(Stretch *s, const float *data, size_t frames, int take,
                             float *out, int count) noexcept {
    try {
        s->process(Input{data, frames}, take, Output{out}, count);
        return true;
    } catch (...) {
        return false;
    }
}

extern "C" void moss_free(Stretch *s) noexcept {
    delete s;
}
