// SPDX-License-Identifier: MIT OR Apache-2.0
#pragma once
#include "bridge_core.h"

namespace yap_bridge {
struct ClockStep { uint64_t frames; uint64_t remainder; };

// Frames from elapsed 100ns units, preserving fractional frames. Splitting the
// whole seconds avoids truncating sub-ms wakes or overflowing a 32-bit product
// when a timer resumes after a long scheduling gap. Used by the real WaveRT path.
inline ClockStep advance_48k_clock(uint64_t elapsed_hns, uint64_t remainder) noexcept {
    const uint64_t scaled = (elapsed_hns % 10000000) * 48000 + remainder;
    return {(elapsed_hns / 10000000) * 48000 + scaled / 10000000, scaled % 10000000};
}
} // namespace yap_bridge
