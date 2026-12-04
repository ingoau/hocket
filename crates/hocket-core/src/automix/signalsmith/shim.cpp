#include "signalsmith-stretch.h"

#include <cstddef>
#include <cstdint>
#include <new>

namespace {

using StretchImpl = signalsmith::stretch::SignalsmithStretch<float>;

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
            size_t idx = offset + static_cast<size_t>(i);
            if (idx >= in_frames) return 0.0f;
            return data[idx * channels + ch];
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

HocketSignalsmithStretch* hocket_signalsmith_new(int32_t channels, float sample_rate, int64_t seed) {
    if (channels <= 0 || !(sample_rate > 0.0f)) {
        return nullptr;
    }
    auto* handle = new (std::nothrow) HocketSignalsmithStretch(
        static_cast<long>(seed), static_cast<size_t>(channels));
    if (!handle) {
        return nullptr;
    }
    handle->stretch.presetDefault(channels, sample_rate, false);
    return handle;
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

void hocket_signalsmith_output_seek(
    HocketSignalsmithStretch* handle,
    const float* input,
    size_t in_frames,
    int32_t seek_len) {
    if (!handle || seek_len <= 0) {
        return;
    }
    InterleavedInput view{input, input ? in_frames : 0, handle->channels, 0};
    handle->stretch.outputSeek(view, seek_len);
}

void hocket_signalsmith_process(
    HocketSignalsmithStretch* handle,
    const float* input,
    size_t in_frames,
    size_t in_offset,
    int32_t in_len,
    float* output,
    size_t out_offset,
    int32_t out_len) {
    if (!handle || !output || out_len <= 0) {
        return;
    }
    if (in_len < 0) {
        in_len = 0;
    }
    InterleavedInput in_view{input, input ? in_frames : 0, handle->channels, in_offset};
    InterleavedOutput out_view{output, handle->channels, out_offset};
    handle->stretch.process(in_view, in_len, out_view, out_len);
}

} // extern "C"
