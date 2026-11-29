// SPDX-License-Identifier: MIT OR Apache-2.0
#pragma once
#include "../shared/bridge_core.h"
#include <span>
namespace yap::prototype {
using StereoPcm16 = yap_bridge::StereoPcm16;
using BridgeStats = yap_bridge::BridgeStats;
template<size_t CapacityFrames = 960>
class AudioBridge final : public yap_bridge::AudioBridge<CapacityFrames> {
public:
    void submit(std::span<const StereoPcm16> input) noexcept {
        yap_bridge::AudioBridge<CapacityFrames>::submit(input.data(), input.size());
    }
    void capture(std::span<int16_t> output) noexcept {
        yap_bridge::AudioBridge<CapacityFrames>::capture(output.data(), output.size());
    }
};
} // namespace yap::prototype
