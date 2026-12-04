#include "signalsmith-stretch.h"

#include <cmath>
#include <cstddef>
#include <cstdint>
#include <new>
#include <random>

namespace {

// Explicit mt19937 so PRNG behaviour is identical across libstdc++, libc++ and MSVC.
using StretchImpl = signalsmith::stretch::SignalsmithStretch<float, std::mt19937>;

constexpr int32_t MAX_CHANNELS = 64;
constexpr float MIN_SAMPLE_RATE = 1000.0f;
constexpr float MAX_SAMPLE_RATE = 768000.0f;

// Interleaved PCM view that zero-pads past `in_frames`, so callers can feed
// lookahead/tail frames past the end of the source slice without extra copies.
struct InterleavedInput {
    const float* data;
    size_t in_frames;
    size_t channels;
    size_t offset;

    struct Channel {
        const float* data;
        size_t in_frames;
        size_t channels;
        size_t offset;
        size_t ch;

        float operator[](int i) const {
            if (i < 0) return 0.0f;
            size_t ui = static_cast<size_t>(i);
            if (offset >= in_frames || ui >= in_frames - offset) return 0.0f;
            return data[(offset + ui) * channels + ch];
        }
    };

    Channel operator[](int c) const {
        return Channel{data, in_frames, channels, offset, static_cast<size_t>(c)};
    }
};

struct InterleavedOutput {
    float* data;
    size_t channels;
    size_t offset;

    struct Channel {
        float* data;
        size_t channels;
        size_t offset;
        size_t ch;

        float& operator[](int i) const {
            size_t idx = offset + static_cast<size_t>(i);
            return data[idx * channels + ch];
        }
    };

    Channel operator[](int c) const {
        return Channel{data, channels, offset, static_cast<size_t>(c)};
    }
};

} // namespace

struct HocketSignalsmithStretch {
    StretchImpl stretch;
    size_t channels;

    explicit HocketSignalsmithStretch(long seed, size_t ch) : stretch(seed), channels(ch) {}
};

extern "C" {

HocketSignalsmithStretch* hocket_signalsmith_new(int32_t channels, float sample_rate, int32_t seed) {
    if (channels <= 0 || channels > MAX_CHANNELS || !std::isfinite(sample_rate) ||
        sample_rate < MIN_SAMPLE_RATE || sample_rate > MAX_SAMPLE_RATE) {
        return nullptr;
    }
    HocketSignalsmithStretch* handle = nullptr;
#if defined(__cpp_exceptions) || defined(_CPPUNWIND)
    try {
#endif
        handle = new (std::nothrow) HocketSignalsmithStretch(
            static_cast<long>(seed), static_cast<size_t>(channels));
        if (!handle) {
            return nullptr;
        }
        handle->stretch.presetDefault(channels, sample_rate, false);
        return handle;
#if defined(__cpp_exceptions) || defined(_CPPUNWIND)
    } catch (...) {
        delete handle;
        return nullptr;
    }
#endif
}

void hocket_signalsmith_free(HocketSignalsmithStretch* handle) {
    delete handle;
}

int32_t hocket_signalsmith_input_latency(const HocketSignalsmithStretch* handle) {
    return handle ? static_cast<int32_t>(handle->stretch.inputLatency()) : 0;
}

int32_t hocket_signalsmith_output_latency(const HocketSignalsmithStretch* handle) {
    return handle ? static_cast<int32_t>(handle->stretch.outputLatency()) : 0;
}

bool hocket_signalsmith_output_seek(
    HocketSignalsmithStretch* handle,
    const float* input,
    size_t in_frames,
    int32_t seek_len) {
    if (!handle || seek_len <= 0) {
        return false;
    }
#if defined(__cpp_exceptions) || defined(_CPPUNWIND)
    try {
#endif
        InterleavedInput view{input, input ? in_frames : 0, handle->channels, 0};
        handle->stretch.outputSeek(view, seek_len);
        return true;
#if defined(__cpp_exceptions) || defined(_CPPUNWIND)
    } catch (...) {
        return false;
    }
#endif
}

bool hocket_signalsmith_process(
    HocketSignalsmithStretch* handle,
    const float* input,
    size_t in_frames,
    size_t in_offset,
    int32_t in_len,
    float* output,
    size_t out_frames,
    size_t out_offset,
    int32_t out_len) {
    if (!handle || !output || out_len <= 0 || in_len < 0) {
        return false;
    }
    size_t uout_len = static_cast<size_t>(out_len);
    if (out_offset > out_frames || uout_len > out_frames - out_offset) {
        return false;
    }
#if defined(__cpp_exceptions) || defined(_CPPUNWIND)
    try {
#endif
        InterleavedInput in_view{input, input ? in_frames : 0, handle->channels, in_offset};
        InterleavedOutput out_view{output, handle->channels, out_offset};
        handle->stretch.process(in_view, in_len, out_view, out_len);
        return true;
#if defined(__cpp_exceptions) || defined(_CPPUNWIND)
    } catch (...) {
        return false;
    }
#endif
}

} // extern "C"
