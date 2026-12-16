#pragma once

#include "rust/cxx.h"

#include <NCollection_IndexedDataMap.hxx>
#include <NCollection_IndexedMap.hxx>
#include <NCollection_List.hxx>
#include <TopAbs_ShapeEnum.hxx>
#include <TopTools_ShapeMapHasher.hxx>
#include <TopoDS_Shape.hxx>

#include <cstddef>
#include <cstdint>
#include <memory>
#include <vector>

class BRepBuilderAPI_MakeShape;

namespace cad::occt_shim {

struct ShimStatus;
struct ShimHistoryEntry;
struct ShimMeshData;

using ShapeIndexedMap = NCollection_IndexedMap<TopoDS_Shape, TopTools_ShapeMapHasher>;
using ShapeAncestorsMap = NCollection_IndexedDataMap<
    TopoDS_Shape,
    NCollection_List<TopoDS_Shape>,
    TopTools_ShapeMapHasher>;

struct OcctShapeWrap {
    TopoDS_Shape shape;
};

void ensure_occt_stdio_hygiene() noexcept;

std::vector<std::uint32_t> collect_mapped_shape_indices(
    const NCollection_List<TopoDS_Shape>& shapes,
    const ShapeIndexedMap& output_map,
    TopAbs_ShapeEnum expected_type);

void extract_face_history(
    BRepBuilderAPI_MakeShape& builder,
    const ShapeIndexedMap& input_faces,
    const ShapeIndexedMap& output_faces,
    bool include_unmodified_identity,
    rust::Vec<ShimHistoryEntry>& out_history);

void append_generated_face_entries_from_subshapes(
    BRepBuilderAPI_MakeShape& builder,
    const ShapeIndexedMap& subshapes,
    const ShapeAncestorsMap& subshape_to_faces,
    const ShapeIndexedMap& input_faces,
    const ShapeIndexedMap& output_faces,
    rust::Vec<ShimHistoryEntry>& out_history);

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
