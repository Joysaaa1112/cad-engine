#pragma once

#include "rust/cxx.h"
#include "shim_brep.hpp"

#include <array>
#include <cstdint>
#include <memory>

namespace cad::occt_shim {

struct ShimStatus;
struct ShimPlane3D;
struct ShimProfile2D;
struct ShimOriginFaceEntry;
struct ShimHistoryEntry;
struct ShimEdgeHistoryEntry;
enum class ShimBooleanOp : std::uint8_t;

std::unique_ptr<OcctShapeWrap> extrude_profile(
    const ShimPlane3D& plane,
    const ShimProfile2D& profile,
    double depth,
    bool symmetric,
    bool flip_direction,
    rust::Vec<ShimOriginFaceEntry>& out_origins,
    ShimStatus& status) noexcept;

std::unique_ptr<OcctShapeWrap> revolve_profile(
    const ShimPlane3D& plane,
    const ShimProfile2D& profile,
    std::array<double, 3> axis_origin,
    std::array<double, 3> axis_dir,
    double angle_rad,
    rust::Vec<ShimOriginFaceEntry>& out_origins,
    ShimStatus& status) noexcept;

std::unique_ptr<OcctShapeWrap> boolean_op(
    const OcctShapeWrap& base,
    const OcctShapeWrap& tool,
    ShimBooleanOp op,
    rust::Vec<ShimHistoryEntry>& out_base_history,
    rust::Vec<ShimHistoryEntry>& out_tool_history,
    ShimStatus& status) noexcept;

std::unique_ptr<OcctShapeWrap> fillet_edges(
    const OcctShapeWrap& input,
    rust::Slice<const std::uint32_t> edge_indices,
    double radius,
    rust::Vec<ShimHistoryEntry>& out_face_history,
    rust::Vec<ShimEdgeHistoryEntry>& out_edge_history,
    ShimStatus& status) noexcept;

std::unique_ptr<OcctShapeWrap> chamfer_edges(
    const OcctShapeWrap& input,
    rust::Slice<const std::uint32_t> edge_indices,
    double dist1,
    double dist2,
    rust::Vec<ShimHistoryEntry>& out_face_history,
    rust::Vec<ShimEdgeHistoryEntry>& out_edge_history,
    ShimStatus& status) noexcept;

} // namespace cad::occt_shim
