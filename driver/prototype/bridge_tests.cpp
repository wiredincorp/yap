// SPDX-License-Identifier: MIT OR Apache-2.0
#include "audio_bridge.h"
#include "../shared/device_clock.h"

#include <algorithm>
#include <array>
#include <cstdlib>
#include <deque>
#include <iostream>
#include <limits>
#include <random>
#include <stdexcept>
#include <utility>

using yap::prototype::AudioBridge;
using yap::prototype::StereoPcm16;

void require(bool condition, const char* message) {
    // Unlike assert, these checks also run in Release builds.
    if (!condition) {
        throw std::runtime_error(message);
    }
}

template<std::size_t Capacity>
void start(AudioBridge<Capacity>& bridge) {
    bridge.set_render_running(true);
    bridge.set_capture_running(true);
}

void silence_and_position() {
    AudioBridge<> bridge;
    std::array<std::int16_t, 480> output;
    output.fill(1234);
    bridge.capture(output);
    require(std::ranges::all_of(output, [](auto v) { return v == 0; }),
            "Stopped capture exposed uninitialized audio");
    require(bridge.stats().capture_position == 0, "Stopped clock advanced");
    bridge.set_capture_running(true);
    for (int i = 0; i < 100; ++i) {
        output.fill(1234);
        bridge.capture(output);
        require(std::ranges::all_of(output, [](auto v) { return v == 0; }),
                "Missing source did not produce silence");
    }
    require(bridge.stats().capture_position == 48'000, "Silent clock drifted");
    require(bridge.stats().silent_frames == 48'000, "Silent frames uncounted");
}

void downmix_and_packet_boundaries() {
    AudioBridge<8> bridge;
    start(bridge);
    constexpr auto min = std::numeric_limits<std::int16_t>::min();
    constexpr auto max = std::numeric_limits<std::int16_t>::max();
    const std::array<StereoPcm16, 6> input{{
        {max, max}, {min, min}, {min, max}, {1000, -500}, {3000, 0}, {-3, 0}
    }};
    bridge.submit(input);
    std::array<std::int16_t, 2> first{};
    std::array<std::int16_t, 6> second{};
    bridge.capture(first);
    bridge.capture(second);
    require(first == std::array<std::int16_t, 2>{max, min}, "PCM16 overflow");
    require(second == std::array<std::int16_t, 6>{0, 250, 1500, -1, 0, 0},
            "Downmix, packet continuity or underrun tail is incorrect");
    require(bridge.stats().delivered_frames == 6, "Delivered count wrong");
    require(bridge.stats().silent_frames == 2, "Underrun tail count wrong");
}

void overflow_keeps_recent_audio() {
    AudioBridge<4> bridge;
    start(bridge);
    const std::array<StereoPcm16, 7> input{{
        {1, 1}, {2, 2}, {3, 3}, {4, 4}, {5, 5}, {6, 6}, {7, 7}
    }};
    bridge.submit(input);
    require(bridge.queued_frames() == 4, "Queue exceeded bound");
    std::array<std::int16_t, 4> output{};
    bridge.capture(output);
    require(output == std::array<std::int16_t, 4>{4, 5, 6, 7},
            "Overflow replayed oldest audio");
    require(bridge.stats().overflow_frames == 3, "Overflow not counted");
}

void stream_lifecycle_drops_stale_audio() {
    AudioBridge<8> bridge;
    const std::array<StereoPcm16, 2> secret{{{1234, 1234}, {5678, 5678}}};
    std::array<std::int16_t, 2> output{};
    bridge.set_render_running(true);
    bridge.submit(secret);
    bridge.set_capture_running(true);
    bridge.capture(output);
    require(output == std::array<std::int16_t, 2>{}, "Late consumer got old audio");

    bridge.submit(secret);
    // Repeated RUN notifications must not flush valid queued samples.
    bridge.set_render_running(true);
    bridge.set_capture_running(true);
    bridge.capture(output);
    require(output[0] == 1234 && output[1] == 5678, "Repeated RUN lost audio");

    bridge.submit(secret);
    bridge.set_render_running(false); // Engine exits or crashes / KS teardown.
    bridge.capture(output);
    require(output == std::array<std::int16_t, 2>{}, "Dead producer audio replayed");
    require(bridge.stats().capture_position == 6, "Source exit stopped capture clock");
    bridge.submit(secret);
    bridge.set_render_running(true);
    bridge.capture(output);
    require(output == std::array<std::int16_t, 2>{}, "Stopped producer queued audio");

    bridge.submit(secret);
    bridge.set_capture_running(false);
    bridge.set_capture_running(true);
    bridge.capture(output);
    require(output == std::array<std::int16_t, 2>{}, "Capture restart replayed audio");
    require(bridge.stats().capture_position == 2, "Capture position did not reset");

    bridge.submit(secret);
    bridge.disconnect();
    start(bridge);
    bridge.capture(output);
    require(output == std::array<std::int16_t, 2>{}, "Power/resume replayed audio");
    require(bridge.stats().flushed_frames == 6, "Transitions lost flush accounting");
    require(bridge.stats().discarded_frames == 4, "Inactive input not counted");
}

void random_packet_schedules_match_reference() {
    AudioBridge<960> bridge;
    start(bridge);
    std::deque<std::int16_t> reference;
    std::mt19937 random(0x594150);
    std::uint64_t submitted = 0, overflow = 0, delivered = 0, silence = 0;
    std::uint64_t position = 0;
    std::array<StereoPcm16, 1200> input{};
    std::array<std::int16_t, 1200> output{};
    // Unequal packet sizes, partial reads, many wraps, gaps and bursts larger
    // than capacity. Reference uses a different representation (a deque).
    for (int step = 0; step < 50'000; ++step) {
        const auto frames = static_cast<std::size_t>(random() % 1201);
        if ((random() & 1U) != 0) {
            for (std::size_t i = 0; i < frames; ++i) {
                const auto value = static_cast<std::int16_t>(
                    static_cast<std::int32_t>(random() % 65'536) - 32'768);
                input[i] = {value, value};
                reference.push_back(value);
                if (reference.size() > bridge.capacity_frames) {
                    reference.pop_front();
                    ++overflow;
                }
            }
            bridge.submit(std::span(input).first(frames));
            submitted += frames;
        } else {
            bridge.capture(std::span(output).first(frames));
            position += frames;
            for (std::size_t i = 0; i < frames; ++i) {
                if (reference.empty()) {
                    require(output[i] == 0, "Random underrun leaked audio");
                    ++silence;
                } else {
                    require(output[i] == reference.front(), "Random audio corruption");
                    reference.pop_front();
                    ++delivered;
                }
            }
        }
        require(bridge.queued_frames() == reference.size(), "Random queue mismatch");
    }
    const auto& stats = bridge.stats();
    require(stats.submitted_frames == submitted, "Random submit count mismatch");
    require(stats.overflow_frames == overflow, "Random overflow count mismatch");
    require(stats.delivered_frames == delivered, "Random delivery count mismatch");
    require(stats.silent_frames == silence, "Random silence count mismatch");
    require(stats.capture_position == position, "Random position mismatch");
    require(submitted == delivered + overflow + bridge.queued_frames(),
            "Frames disappeared without accounting");
}

void fractional_and_long_gap_clock() {
    std::mt19937 random(0x434c4f43);
    std::uint64_t elapsed = 0, position = 0, carry = 0;
    for (int i = 0; i < 100'000; ++i) {
        const std::uint64_t delta = random() % 200'000;
        elapsed += delta;
        const auto step = yap_bridge::advance_48k_clock(delta, carry);
        position += step.frames;
        carry = step.remainder;
        require(position == elapsed * 48'000 / 10'000'000,
                "Fractional clock wakes accumulated drift");
        require(carry < 10'000'000, "Clock remainder escaped bounds");
    }
    // Eight hours without a callback must advance time, without a 32-bit byte
    // product overflow or a callback loop over the missed circular buffers.
    const auto gap = yap_bridge::advance_48k_clock(8ULL * 3600 * 10'000'000, 0);
    require(gap.frames == 8ULL * 3600 * 48'000 && gap.remainder == 0,
            "Long scheduling gap corrupted device time");
}

void scheduling_gap_flush() {
    AudioBridge<> bridge;
    start(bridge);
    const std::array<StereoPcm16, 2> input{{{1, 1}, {2, 2}}};
    bridge.submit(input);
    bridge.discard_pending();
    std::array<std::int16_t, 2> output{999, 999};
    bridge.capture(output);
    require(output == std::array<std::int16_t, 2>{}, "Scheduling gap retained audio");
    bridge.submit(input);
    bridge.capture(output);
    require(output == std::array<std::int16_t, 2>{1, 2}, "Gap flush stopped the stream");
}

int main() {
    const std::array tests{
        std::pair{"silence and capture clock", silence_and_position},
        std::pair{"PCM16 downmix and packet boundaries", downmix_and_packet_boundaries},
        std::pair{"bounded overflow", overflow_keeps_recent_audio},
        std::pair{"stream lifecycle", stream_lifecycle_drops_stale_audio},
        std::pair{"50,000 random packet schedules", random_packet_schedules_match_reference},
        std::pair{"fractional wakes and eight-hour scheduling gap", fractional_and_long_gap_clock},
        std::pair{"scheduling gap flush and recovery", scheduling_gap_flush}
    };
    try {
        for (const auto& [name, test] : tests) {
            test();
            std::cout << "PASS " << name << '\n';
        }
    } catch (const std::exception& error) {
        std::cerr << "FAIL " << error.what() << '\n';
        return EXIT_FAILURE;
    }
    return EXIT_SUCCESS;
}
