#pragma once

#include "shim_brep.hpp"

#include <cstdint>

namespace cad::occt_shim {

struct ShimStatus;
struct ShimShapeTopologyInfo;
struct ShimMassProperties;
struct ShimDistanceResult;
enum class ShimTopoKind : std::uint8_t;

void inspect_topology(
    const OcctShapeWrap& input,
    ShimShapeTopologyInfo& out_info,
    ShimStatus& status) noexcept;

void mass_properties(
    const OcctShapeWrap& input,
    ShimMassProperties& out_props,
    ShimStatus& status) noexcept;

void measure_distance(
    const OcctShapeWrap& input,
    ShimTopoKind kind_a,
    std::uint32_t idx_a,
    ShimTopoKind kind_b,
    std::uint32_t idx_b,
    ShimDistanceResult& out_result,
    ShimStatus& status) noexcept;

} // namespace cad::occt_shim
