#pragma once

#include "rust/cxx.h"

#include <TopoDS_Shape.hxx>

#include <cstddef>
#include <memory>

namespace cad::occt_shim {

struct ShimStatus;
struct ShimHistoryEntry;
struct ShimMeshData;

struct OcctShapeWrap {
    TopoDS_Shape shape;
};

std::unique_ptr<OcctShapeWrap> make_box(
    double dx,
    double dy,
    double dz,
    ShimStatus& status) noexcept;

std::unique_ptr<OcctShapeWrap> fillet_all_edges(
    const OcctShapeWrap& input,
    double radius,
    rust::Vec<ShimHistoryEntry>& out_history,
    ShimStatus& status) noexcept;

void tessellate(
    const OcctShapeWrap& input,
    double linear_deflection,
    double angular_deflection_rad,
    ShimMeshData& out_mesh,
    ShimStatus& status) noexcept;

void export_step(
    const OcctShapeWrap& input,
    rust::Str path,
    ShimStatus& status) noexcept;

std::unique_ptr<OcctShapeWrap> import_step(
    rust::Str path,
    ShimStatus& status) noexcept;

double shape_volume(
    const OcctShapeWrap& input,
    ShimStatus& status) noexcept;

std::size_t shape_face_count(const OcctShapeWrap& input) noexcept;

std::size_t shape_edge_count(const OcctShapeWrap& input) noexcept;

} // namespace cad::occt_shim
