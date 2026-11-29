// SPDX-License-Identifier: MIT OR Apache-2.0
#pragma once
#ifndef _KERNEL_MODE
#include <stdint.h>
#include <stddef.h>
#endif

// Allocation-free PCM transport, shared by the kernel adapter and user-mode
// tests. The owner MUST serialize every access, including state and statistics.
// No STL, Windows APIs, exceptions, pointers to streams, or untrusted metadata.
namespace yap_bridge {
#ifdef _KERNEL_MODE
// Use kernel primitive types; the user-mode CRT headers conflict with km/crt.
using int16_t = short;
using int32_t = int;
using uint32_t = unsigned int;
using uint64_t = unsigned long long;
#endif
struct StereoPcm16 { int16_t left; int16_t right; };
static_assert(sizeof(StereoPcm16) == 4, "Stereo PCM16 frame layout");

struct BridgeStats {
    uint64_t submitted_frames = 0;
    uint64_t discarded_frames = 0;
    uint64_t overflow_frames = 0;
    uint64_t delivered_frames = 0;
    uint64_t silent_frames = 0;
    uint64_t flushed_frames = 0;
    uint64_t capture_position = 0;
};

template<size_t CapacityFrames = 960>
class AudioBridge {
    static_assert(CapacityFrames > 0, "Queue must have capacity");
public:
    static constexpr uint32_t sample_rate = 48000;
    static constexpr size_t capacity_frames = CapacityFrames;
    void set_render_running(bool running) noexcept {
        if (render_running_ != running) { flush(); render_running_ = running; }
    }
    void set_capture_running(bool running) noexcept {
        if (capture_running_ != running) {
            flush(); capture_running_ = running; stats_.capture_position = 0;
        }
    }
    void disconnect() noexcept {
        set_render_running(false); set_capture_running(false);
    }
    void discard_pending() noexcept { flush(); }
    void submit(const StereoPcm16* input, size_t frames) noexcept {
        stats_.submitted_frames += frames;
        if (!render_running_ || !capture_running_) {
            stats_.discarded_frames += frames; return;
        }
        for (size_t i = 0; i < frames; ++i) {
            if (size_ == CapacityFrames) {
                read_ = (read_ + 1) % CapacityFrames;
                --size_; ++stats_.overflow_frames;
            }
            // Snapshot each shared-buffer sample once before arithmetic.
            const int32_t left = input[i].left;
            const int32_t right = input[i].right;
            samples_[(read_ + size_) % CapacityFrames] =
                static_cast<int16_t>((left + right) / 2);
            ++size_;
        }
    }
    void capture(int16_t* output, size_t frames) noexcept {
        for (size_t i = 0; i < frames; ++i) {
            output[i] = 0;
            if (!capture_running_) { continue; }
            ++stats_.capture_position;
            if (size_ == 0) { ++stats_.silent_frames; continue; }
            output[i] = samples_[read_];
            read_ = (read_ + 1) % CapacityFrames;
            --size_; ++stats_.delivered_frames;
        }
    }
    size_t queued_frames() const noexcept { return size_; }
    const BridgeStats& stats() const noexcept { return stats_; }
private:
    void flush() noexcept {
        stats_.flushed_frames += size_;
        for (size_t i = 0; i < CapacityFrames; ++i) { samples_[i] = 0; }
        read_ = 0; size_ = 0;
    }
    int16_t samples_[CapacityFrames]{};
    size_t read_ = 0, size_ = 0;
    bool render_running_ = false, capture_running_ = false;
    BridgeStats stats_{};
};
} // namespace yap_bridge
