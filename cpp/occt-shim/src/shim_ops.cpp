#include "cad-kernel-occt/src/ffi.rs.h"
#include "shim_ops.hpp"
#include "shim_brep.hpp"
#include "shim_common.hpp"

#include <BRepAdaptor_Curve.hxx>
#include <BRepAlgoAPI_BooleanOperation.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepBuilderAPI_MakeEdge.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakeShape.hxx>
#include <BRepBuilderAPI_MakeWire.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepFilletAPI_MakeChamfer.hxx>
#include <BRepFilletAPI_MakeFillet.hxx>
#include <BRepGProp.hxx>
#include <BRepLib.hxx>
#include <BRepPrimAPI_MakePrism.hxx>
#include <BRepPrimAPI_MakeRevol.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <GC_MakeArcOfCircle.hxx>
#include <GC_MakeSegment.hxx>
#include <GProp_GProps.hxx>
#include <Geom_Plane.hxx>
#include <NCollection_List.hxx>
#include <Precision.hxx>
#include <ShapeFix_Face.hxx>
#include <ShapeFix_Wire.hxx>
#include <TopAbs_Orientation.hxx>
#include <TopAbs_ShapeEnum.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <TopoDS_Solid.hxx>
#include <TopoDS_Wire.hxx>
#include <gp_Ax1.hxx>
#include <gp_Ax2.hxx>
#include <gp_Ax3.hxx>
#include <gp_Circ.hxx>
#include <gp_Dir.hxx>
#include <gp_Pln.hxx>
#include <gp_Pnt.hxx>
#include <gp_Vec.hxx>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <limits>
#include <memory>
#include <utility>
#include <vector>

namespace cad::occt_shim {

namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr double kLinearTolMm = 1e-6;
constexpr double kAngularTolRad = 1e-9;
constexpr double kBooleanFuzzyMm = 1e-5;

bool is_finite_vec3(const std::array<double, 3>& v) noexcept {
    return std::isfinite(v[0]) && std::isfinite(v[1]) && std::isfinite(v[2]);
}

bool is_finite_vec2(const std::array<double, 2>& v) noexcept {
    return std::isfinite(v[0]) && std::isfinite(v[1]);
}

struct PlaneFrame {
    gp_Pnt origin;
    gp_Vec x_dir;
    gp_Vec y_dir;
    gp_Ax3 ax3;
};

gp_Pnt eval_plane_2d(const PlaneFrame& frame, double u, double v) noexcept {
    return gp_Pnt(
        frame.origin.X() + u * frame.x_dir.X() + v * frame.y_dir.X(),
        frame.origin.Y() + u * frame.x_dir.Y() + v * frame.y_dir.Y(),
        frame.origin.Z() + u * frame.x_dir.Z() + v * frame.y_dir.Z());
}

bool validate_plane_and_frame(const ShimPlane3D& plane, PlaneFrame& out_frame, ShimStatus& status) {
    if (!is_finite_vec3(plane.origin) || !is_finite_vec3(plane.x_axis) ||
        !is_finite_vec3(plane.y_axis) || !is_finite_vec3(plane.normal)) {
        set_status(status, ShimErrorCode::InvalidInput, "plane contains non-finite coordinates");
        return false;
    }

    gp_Vec x_vec(plane.x_axis[0], plane.x_axis[1], plane.x_axis[2]);
    gp_Vec y_vec(plane.y_axis[0], plane.y_axis[1], plane.y_axis[2]);
    gp_Vec n_vec(plane.normal[0], plane.normal[1], plane.normal[2]);

    if (x_vec.Magnitude() <= 1e-9 || y_vec.Magnitude() <= 1e-9 || n_vec.Magnitude() <= 1e-9) {
        set_status(status, ShimErrorCode::InvalidInput, "plane axes must have non-zero length");
        return false;
    }

    x_vec.Normalize();
    y_vec.Normalize();
    n_vec.Normalize();

    if (std::abs(x_vec.Dot(n_vec)) > 1e-4 ||
        std::abs(y_vec.Dot(n_vec)) > 1e-4 ||
        std::abs(x_vec.Dot(y_vec)) > 1e-4) {
        set_status(status, ShimErrorCode::InvalidInput, "plane axes must be mutually orthogonal");
        return false;
    }

    if (n_vec.Crossed(x_vec).Dot(y_vec) < 0.99) {
        set_status(status, ShimErrorCode::InvalidInput, "plane frame must be right-handed");
        return false;
    }

    const gp_Pnt origin(plane.origin[0], plane.origin[1], plane.origin[2]);
    out_frame = PlaneFrame{
        origin,
        x_vec,
        n_vec.Crossed(x_vec),
        gp_Ax3(origin, gp_Dir(n_vec), gp_Dir(x_vec)),
    };
    return true;
}

struct CurveSample {
    TopoDS_Edge edge;
    gp_Pnt mid_pt;
    std::uint32_t entity_id;
    std::uint32_t seg_idx;
};

struct TaggedFaceEdge {
    TopoDS_Edge edge;
    std::uint32_t entity_id;
    std::uint32_t seg_idx;
};

bool append_line_edge(
    const PlaneFrame& frame,
    const ShimProfileCurve2D& c,
    std::vector<TopoDS_Edge>& edges,
    std::vector<CurveSample>& samples,
    double& twice_signed_area,
    ShimStatus& status) {
    if (!is_finite_vec2(c.p0) || !is_finite_vec2(c.p1)) {
        set_status(status, ShimErrorCode::InvalidInput, "line segment contains non-finite coordinates");
        return false;
    }
    const gp_Pnt p0_3d = eval_plane_2d(frame, c.p0[0], c.p0[1]);
    const gp_Pnt p1_3d = eval_plane_2d(frame, c.p1[0], c.p1[1]);
    if (p0_3d.Distance(p1_3d) < kLinearTolMm) {
        set_status(status, ShimErrorCode::InvalidInput, "profile contains zero-length line segment");
        return false;
    }
    GC_MakeSegment seg(p0_3d, p1_3d);
    if (!seg.IsDone()) {
        set_status(status, ShimErrorCode::OcctFailure, "GC_MakeSegment failed for profile line");
        return false;
    }
    BRepBuilderAPI_MakeEdge edge_maker(seg.Value());
    if (!edge_maker.IsDone()) {
        set_status(status, ShimErrorCode::OcctFailure, "BRepBuilderAPI_MakeEdge failed for profile line");
        return false;
    }
    const TopoDS_Edge edge = edge_maker.Edge();
    edges.push_back(edge);
    twice_signed_area += c.p0[0] * c.p1[1] - c.p1[0] * c.p0[1];
    samples.push_back(CurveSample{
        edge,
        eval_plane_2d(frame, 0.5 * (c.p0[0] + c.p1[0]), 0.5 * (c.p0[1] + c.p1[1])),
        c.entity_id,
        c.seg_idx,
    });
    return true;
}

bool append_arc_edge(
    const PlaneFrame& frame,
    const ShimProfileCurve2D& c,
    std::vector<TopoDS_Edge>& edges,
    std::vector<CurveSample>& samples,
    double& twice_signed_area,
    ShimStatus& status) {
    if (!is_finite_vec2(c.center) || !std::isfinite(c.radius) ||
        !std::isfinite(c.start_angle) || !std::isfinite(c.end_angle) ||
        c.radius < kLinearTolMm) {
        set_status(status, ShimErrorCode::InvalidInput, "arc profile curve has invalid parameters");
        return false;
    }
    double delta = c.ccw
        ? std::fmod(c.end_angle - c.start_angle, 2.0 * kPi)
        : std::fmod(c.start_angle - c.end_angle, 2.0 * kPi);
    if (delta < 0.0) {
        delta += 2.0 * kPi;
    }
    if (delta < kAngularTolRad || delta > 2.0 * kPi - kAngularTolRad) {
        set_status(status, ShimErrorCode::InvalidInput, "arc profile curve has degenerate sweep angle");
        return false;
    }
    if (c.radius * delta < kLinearTolMm) {
        set_status(status, ShimErrorCode::InvalidInput, "arc profile curve is shorter than linear tolerance");
        return false;
    }

    const double sign = c.ccw ? 1.0 : -1.0;
    const double mid_angle = c.start_angle + sign * 0.5 * delta;
    const gp_Pnt p_start = eval_plane_2d(
        frame,
        c.center[0] + c.radius * std::cos(c.start_angle),
        c.center[1] + c.radius * std::sin(c.start_angle));
    const gp_Pnt p_mid = eval_plane_2d(
        frame,
        c.center[0] + c.radius * std::cos(mid_angle),
        c.center[1] + c.radius * std::sin(mid_angle));
    const gp_Pnt p_end = eval_plane_2d(
        frame,
        c.center[0] + c.radius * std::cos(c.end_angle),
        c.center[1] + c.radius * std::sin(c.end_angle));
    if (p_start.Distance(p_end) < kLinearTolMm) {
        set_status(status, ShimErrorCode::InvalidInput, "arc endpoints coincide; use Circle for full circles");
        return false;
    }

    GC_MakeArcOfCircle arc_maker(p_start, p_mid, p_end);
    if (!arc_maker.IsDone()) {
        set_status(status, ShimErrorCode::OcctFailure, "GC_MakeArcOfCircle failed for profile arc");
        return false;
    }
    BRepBuilderAPI_MakeEdge edge_maker(arc_maker.Value());
    if (!edge_maker.IsDone()) {
        set_status(status, ShimErrorCode::OcctFailure, "BRepBuilderAPI_MakeEdge failed for profile arc");
        return false;
    }
    const TopoDS_Edge edge = edge_maker.Edge();
    edges.push_back(edge);

    constexpr int kArcAreaSamples = 16;
    double prev_x = c.center[0] + c.radius * std::cos(c.start_angle);
    double prev_y = c.center[1] + c.radius * std::sin(c.start_angle);
    for (int s = 1; s <= kArcAreaSamples; ++s) {
        const double ang = c.start_angle + sign * delta * (static_cast<double>(s) / kArcAreaSamples);
        const double nx = c.center[0] + c.radius * std::cos(ang);
        const double ny = c.center[1] + c.radius * std::sin(ang);
        twice_signed_area += prev_x * ny - nx * prev_y;
        prev_x = nx;
        prev_y = ny;
    }

    samples.push_back(CurveSample{
        edge,
        p_mid,
        c.entity_id,
        c.seg_idx,
    });
    return true;
}

TopoDS_Wire assemble_wire_from_edges(const PlaneFrame& frame, const std::vector<TopoDS_Edge>& edges) {
    BRepBuilderAPI_MakeWire wire_maker;
    for (const TopoDS_Edge& e : edges) {
        wire_maker.Add(e);
    }
    if (wire_maker.IsDone()) {
        return wire_maker.Wire();
    }

    BRepBuilderAPI_MakeWire unordered_maker;
    NCollection_List<TopoDS_Shape> edge_list;
    for (const TopoDS_Edge& e : edges) {
        edge_list.Append(e);
    }
    unordered_maker.Add(edge_list);
    if (unordered_maker.IsDone()) {
        return unordered_maker.Wire();
    }

    BRep_Builder builder;
    TopoDS_Wire raw_wire;
    builder.MakeWire(raw_wire);
    for (const TopoDS_Edge& e : edges) {
        builder.Add(raw_wire, e);
    }
    ShapeFix_Wire sfw;
    sfw.Load(raw_wire);
    sfw.SetSurface(new Geom_Plane(gp_Pln(frame.ax3)));
    sfw.SetPrecision(1e-4);
    sfw.SetMaxTolerance(1e-2);
    sfw.FixReorder();
    sfw.FixConnected(1e-3);
    sfw.FixClosed(1e-3);
    return sfw.Wire();
}

bool build_wire_from_loop(
    const PlaneFrame& frame,
    const ShimProfileLoop2D& loop,
    bool want_ccw,
    TopoDS_Wire& out_wire,
    std::vector<CurveSample>& out_samples,
    ShimStatus& status) {
    if (loop.curves.empty()) {
        set_status(status, ShimErrorCode::InvalidInput, "profile loop cannot be empty");
        return false;
    }

    std::vector<TopoDS_Edge> edges;
    edges.reserve(loop.curves.size());
    double twice_signed_area = 0.0;

    if (loop.curves.size() == 1 && loop.curves[0].kind == ShimProfileCurveKind::Circle) {
        const ShimProfileCurve2D& c = loop.curves[0];
        if (!is_finite_vec2(c.center) || !std::isfinite(c.radius) || c.radius < kLinearTolMm) {
            set_status(status, ShimErrorCode::InvalidInput, "circle profile curve has invalid center or radius");
            return false;
        }
        const gp_Pnt center_3d = eval_plane_2d(frame, c.center[0], c.center[1]);
        const gp_Circ circ(
            gp_Ax2(center_3d, frame.ax3.Direction(), frame.ax3.XDirection()),
            c.radius);
        BRepBuilderAPI_MakeEdge edge_maker(circ);
        if (!edge_maker.IsDone()) {
            set_status(status, ShimErrorCode::OcctFailure, "failed to construct circle edge");
            return false;
        }
        const TopoDS_Edge edge = edge_maker.Edge();
        edges.push_back(edge);
        twice_signed_area = 2.0 * kPi * c.radius * c.radius;
        out_samples.push_back(CurveSample{
            edge,
            eval_plane_2d(frame, c.center[0] + c.radius, c.center[1]),
            c.entity_id,
            c.seg_idx,
        });
    } else {
        for (const ShimProfileCurve2D& c : loop.curves) {
            if (c.kind == ShimProfileCurveKind::Circle) {
                set_status(status, ShimErrorCode::InvalidInput, "multi-curve profile loop cannot contain a full circle");
                return false;
            }
            if (c.kind == ShimProfileCurveKind::Line &&
                !append_line_edge(frame, c, edges, out_samples, twice_signed_area, status)) {
                return false;
            }
            if (c.kind == ShimProfileCurveKind::Arc &&
                !append_arc_edge(frame, c, edges, out_samples, twice_signed_area, status)) {
                return false;
            }
        }
    }

    if (std::abs(twice_signed_area) < 1e-12) {
        set_status(status, ShimErrorCode::InvalidInput, "profile loop has zero enclosed area");
        return false;
    }

    TopoDS_Wire wire = assemble_wire_from_edges(frame, edges);
    if (wire.IsNull() || !wire.Closed()) {
        set_status(status, ShimErrorCode::InvalidInput, "profile loop failed to form a closed wire");
        return false;
    }

    if ((want_ccw && twice_signed_area < 0.0) || (!want_ccw && twice_signed_area > 0.0)) {
        wire.Reverse();
    }
    out_wire = std::move(wire);
    return true;
}

bool build_planar_face(
    const ShimPlane3D& plane,
    const ShimProfile2D& profile,
    TopoDS_Face& out_face,
    std::vector<TaggedFaceEdge>& out_tagged_edges,
    ShimStatus& status) {
    PlaneFrame frame;
    if (!validate_plane_and_frame(plane, frame, status)) {
        return false;
    }

    std::vector<CurveSample> samples;
    TopoDS_Wire outer_wire;
    if (!build_wire_from_loop(frame, profile.outer, true, outer_wire, samples, status)) {
        return false;
    }

    std::vector<TopoDS_Wire> hole_wires;
    hole_wires.reserve(profile.holes.size());
    for (const ShimProfileLoop2D& hole : profile.holes) {
        TopoDS_Wire hole_wire;
        if (!build_wire_from_loop(frame, hole, false, hole_wire, samples, status)) {
            return false;
        }
        hole_wires.push_back(std::move(hole_wire));
    }

    const gp_Pln pln(frame.ax3);
    BRepBuilderAPI_MakeFace face_maker(pln, outer_wire, true);
    if (!face_maker.IsDone()) {
        set_status(status, ShimErrorCode::OcctFailure, "BRepBuilderAPI_MakeFace failed on outer profile wire");
        return false;
    }

    TopoDS_Face face = face_maker.Face();
    if (face.Orientation() == TopAbs_REVERSED) {
        face.Reverse();
    }

    for (const TopoDS_Wire& hw : hole_wires) {
        BRepBuilderAPI_MakeFace hole_adder(face);
        hole_adder.Add(hw);
        if (!hole_adder.IsDone()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepBuilderAPI_MakeFace failed when adding hole wire");
            return false;
        }
        face = hole_adder.Face();
    }

    BRepCheck_Analyzer analyzer(face);
    if (!analyzer.IsValid()) {
        ShapeFix_Face fixer(face);
        fixer.Perform();
        TopoDS_Face fixed = fixer.Face();
        if (fixed.Orientation() == TopAbs_REVERSED) {
            fixed.Reverse();
        }
        BRepCheck_Analyzer recheck(fixed);
        if (!recheck.IsValid()) {
            set_status(status, ShimErrorCode::OcctFailure, "planar profile face failed BRepCheck_Analyzer");
            return false;
        }
        face = std::move(fixed);
    }

    out_tagged_edges.clear();
    for (TopExp_Explorer exp(face, TopAbs_EDGE); exp.More(); exp.Next()) {
        const TopoDS_Edge& face_edge = TopoDS::Edge(exp.Current());
        if (BRep_Tool::Degenerated(face_edge)) {
            continue;
        }

        const CurveSample* matched = nullptr;
        for (const CurveSample& sample : samples) {
            if (face_edge.IsSame(sample.edge)) {
                matched = &sample;
                break;
            }
        }
        if (matched == nullptr) {
            BRepAdaptor_Curve curve(face_edge);
            const double first = curve.FirstParameter();
            const double last = curve.LastParameter();
            if (std::isfinite(first) && std::isfinite(last)) {
                const gp_Pnt edge_mid = curve.Value(0.5 * (first + last));
                double best_dist = 1e-2;
                for (const CurveSample& sample : samples) {
                    const double d = edge_mid.Distance(sample.mid_pt);
                    if (d < best_dist) {
                        best_dist = d;
                        matched = &sample;
                    }
                }
            }
        }
        if (matched != nullptr) {
            out_tagged_edges.push_back(TaggedFaceEdge{
                face_edge,
                matched->entity_id,
                matched->seg_idx,
            });
        }
    }

    out_face = std::move(face);
    return true;
}

void push_origin_faces(
    const TopoDS_Shape& subshape,
    const ShapeIndexedMap& output_faces,
    ShimFaceOriginKind kind,
    std::uint32_t entity_id,
    std::uint32_t seg_idx,
    std::vector<bool>& seen_faces,
    rust::Vec<ShimOriginFaceEntry>& out_origins) {
    for (TopExp_Explorer exp(subshape, TopAbs_FACE); exp.More(); exp.Next()) {
        const int idx = output_faces.FindIndex(exp.Current());
        if (idx <= 0) {
            continue;
        }
        const auto zero_idx = static_cast<std::size_t>(idx - 1);
        if (!seen_faces[zero_idx]) {
            seen_faces[zero_idx] = true;
            ShimOriginFaceEntry entry{};
            entry.face_index = static_cast<std::uint32_t>(zero_idx);
            entry.kind = kind;
            entry.entity_id = entity_id;
            entry.seg_idx = seg_idx;
            out_origins.push_back(entry);
        }
    }
}

void push_origin_faces_from_list(
    const NCollection_List<TopoDS_Shape>& shapes,
    const ShapeIndexedMap& output_faces,
    ShimFaceOriginKind kind,
    std::uint32_t entity_id,
    std::uint32_t seg_idx,
    std::vector<bool>& seen_faces,
    rust::Vec<ShimOriginFaceEntry>& out_origins) {
    for (const TopoDS_Shape& item : shapes) {
        push_origin_faces(item, output_faces, kind, entity_id, seg_idx, seen_faces, out_origins);
    }
}

bool ensure_positive_solid_and_valid(
    TopoDS_Shape& result,
    const char* context_name,
    ShimStatus& status) {
    if (result.IsNull()) {
        set_status(status, ShimErrorCode::EmptyShape, context_name);
        return false;
    }

    if (result.ShapeType() == TopAbs_SOLID) {
        GProp_GProps vprops;
        BRepGProp::VolumeProperties(result, vprops);
        if (vprops.Mass() < 0.0) {
            TopoDS_Solid solid = TopoDS::Solid(result);
            BRepLib::OrientClosedSolid(solid);
            result = std::move(solid);
        }
    }

    BRepCheck_Analyzer analyzer(result);
    if (!analyzer.IsValid()) {
        set_status(status, ShimErrorCode::OcctFailure, context_name);
        return false;
    }
    return true;
}

bool finalize_local_op_with_history(
    BRepBuilderAPI_MakeShape& builder,
    const TopoDS_Shape& result,
    const ShapeIndexedMap& input_faces,
    const ShapeIndexedMap& input_edges,
    const ShapeAncestorsMap& edge_to_faces,
    const ShapeIndexedMap& input_vertices,
    const ShapeAncestorsMap& vertex_to_faces,
    rust::Vec<ShimHistoryEntry>& out_face_history,
    rust::Vec<ShimEdgeHistoryEntry>& out_edge_history,
    const char* op_name,
    ShimStatus& status) {
    TopoDS_Shape checked = result;
    if (!ensure_positive_solid_and_valid(checked, op_name, status)) {
        return false;
    }

    ShapeIndexedMap output_faces;
    TopExp::MapShapes(checked, TopAbs_FACE, output_faces);
    if (output_faces.Extent() == 0) {
        set_status(status, ShimErrorCode::EmptyShape, "operation produced a shape with zero faces");
        return false;
    }

    ShapeIndexedMap output_edges;
    TopExp::MapShapes(checked, TopAbs_EDGE, output_edges);

    extract_face_history(builder, input_faces, output_faces, true, out_face_history);
    append_generated_face_entries_from_subshapes(
        builder, input_edges, edge_to_faces, input_faces, output_faces, out_face_history);
    append_generated_face_entries_from_subshapes(
        builder, input_vertices, vertex_to_faces, input_faces, output_faces, out_face_history);

    for (int i = 1; i <= input_edges.Extent(); ++i) {
        const TopoDS_Shape& in_edge = input_edges(i);
        const auto src_edge_idx = static_cast<std::uint32_t>(i - 1);

        const auto gen_faces =
            collect_mapped_shape_indices(builder.Generated(in_edge), output_faces, TopAbs_FACE);
        if (!gen_faces.empty()) {
            ShimEdgeHistoryEntry entry{};
            entry.kind = ShimHistoryKind::Generated;
            entry.source_edge_index = src_edge_idx;
            for (const std::uint32_t f_idx : gen_faces) {
                entry.generated_face_indices.push_back(f_idx);
            }
            out_edge_history.push_back(std::move(entry));
        }

        const auto mod_edges =
            collect_mapped_shape_indices(builder.Modified(in_edge), output_edges, TopAbs_EDGE);
        if (!mod_edges.empty()) {
            ShimEdgeHistoryEntry entry{};
            entry.kind = ShimHistoryKind::Modified;
            entry.source_edge_index = src_edge_idx;
            for (const std::uint32_t e_idx : mod_edges) {
                entry.target_edge_indices.push_back(e_idx);
            }
            out_edge_history.push_back(std::move(entry));
        } else if (builder.IsDeleted(in_edge)) {
            ShimEdgeHistoryEntry entry{};
            entry.kind = ShimHistoryKind::Deleted;
            entry.source_edge_index = src_edge_idx;
            out_edge_history.push_back(std::move(entry));
        }
    }

    return true;
}

bool prepare_selected_edges(
    const OcctShapeWrap& input,
    rust::Slice<const std::uint32_t> edge_indices,
    ShapeIndexedMap& out_faces,
    ShapeIndexedMap& out_edges,
    std::vector<TopoDS_Edge>& out_selected,
    ShimStatus& status) {
    if (input.shape.IsNull()) {
        set_status(status, ShimErrorCode::EmptyShape, "cannot modify an empty shape");
        return false;
    }
    if (edge_indices.empty()) {
        set_status(status, ShimErrorCode::InvalidInput, "edge_indices cannot be empty");
        return false;
    }

    TopExp::MapShapes(input.shape, TopAbs_FACE, out_faces);
    if (out_faces.Extent() == 0) {
        set_status(status, ShimErrorCode::EmptyShape, "input shape contains no faces");
        return false;
    }

    TopExp::MapShapes(input.shape, TopAbs_EDGE, out_edges);
    if (out_edges.Extent() == 0) {
        set_status(status, ShimErrorCode::InvalidInput, "input shape contains no edges");
        return false;
    }

    std::vector<std::uint32_t> seen_indices;
    seen_indices.reserve(edge_indices.size());
    out_selected.clear();
    out_selected.reserve(edge_indices.size());

    for (const std::uint32_t idx : edge_indices) {
        if (idx >= static_cast<std::uint32_t>(out_edges.Extent())) {
            set_status(status, ShimErrorCode::InvalidInput, "edge index out of range");
            return false;
        }
        if (std::find(seen_indices.begin(), seen_indices.end(), idx) != seen_indices.end()) {
            continue;
        }
        seen_indices.push_back(idx);

        const TopoDS_Edge& edge = TopoDS::Edge(out_edges(static_cast<int>(idx) + 1));
        if (BRep_Tool::Degenerated(edge)) {
            set_status(status, ShimErrorCode::InvalidInput, "cannot fillet or chamfer a degenerated edge");
            return false;
        }
        out_selected.push_back(edge);
    }

    return true;
}

} // namespace

std::unique_ptr<OcctShapeWrap> extrude_profile(
    const ShimPlane3D& plane,
    const ShimProfile2D& profile,
    double depth,
    bool symmetric,
    bool flip_direction,
    rust::Vec<ShimOriginFaceEntry>& out_origins,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_origins.clear();

    SHIM_TRY_BEGIN
        if (!std::isfinite(depth) || depth < kLinearTolMm) {
            set_status(status, ShimErrorCode::InvalidInput, "extrude depth must be finite and >= 1e-6 mm");
            return nullptr;
        }

        PlaneFrame frame;
        if (!validate_plane_and_frame(plane, frame, status)) {
            return nullptr;
        }

        gp_Vec dir(frame.ax3.Direction());
        if (flip_direction) {
            dir.Reverse();
        }

        ShimPlane3D effective_plane = plane;
        if (symmetric) {
            effective_plane.origin[0] -= 0.5 * depth * dir.X();
            effective_plane.origin[1] -= 0.5 * depth * dir.Y();
            effective_plane.origin[2] -= 0.5 * depth * dir.Z();
        }

        TopoDS_Face face;
        std::vector<TaggedFaceEdge> tagged_edges;
        if (!build_planar_face(effective_plane, profile, face, tagged_edges, status)) {
            return nullptr;
        }

        const gp_Vec sweep_vec = dir * depth;
        BRepPrimAPI_MakePrism prism(face, sweep_vec, true);
        prism.Build();
        if (!prism.IsDone()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepPrimAPI_MakePrism failed");
            return nullptr;
        }

        TopoDS_Shape result = prism.Shape();
        if (!ensure_positive_solid_and_valid(result, "BRepPrimAPI_MakePrism produced an invalid shape", status)) {
            return nullptr;
        }

        ShapeIndexedMap out_faces;
        TopExp::MapShapes(result, TopAbs_FACE, out_faces);
        if (out_faces.Extent() == 0) {
            set_status(status, ShimErrorCode::EmptyShape, "extrude produced zero faces");
            return nullptr;
        }

        std::vector<bool> seen(static_cast<std::size_t>(out_faces.Extent()), false);
        push_origin_faces(
            prism.FirstShape(), out_faces, ShimFaceOriginKind::BottomCap, 0, 0, seen, out_origins);
        push_origin_faces(
            prism.LastShape(), out_faces, ShimFaceOriginKind::TopCap, 0, 0, seen, out_origins);
        for (const TaggedFaceEdge& te : tagged_edges) {
            push_origin_faces_from_list(
                prism.Generated(te.edge),
                out_faces,
                ShimFaceOriginKind::Side,
                te.entity_id,
                te.seg_idx,
                seen,
                out_origins);
        }

        return std::make_unique<OcctShapeWrap>(OcctShapeWrap{std::move(result)});
    SHIM_TRY_END(status)
    return nullptr;
}

std::unique_ptr<OcctShapeWrap> revolve_profile(
    const ShimPlane3D& plane,
    const ShimProfile2D& profile,
    std::array<double, 3> axis_origin,
    std::array<double, 3> axis_dir,
    double angle_rad,
    rust::Vec<ShimOriginFaceEntry>& out_origins,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_origins.clear();

    SHIM_TRY_BEGIN
        if (!std::isfinite(angle_rad) || angle_rad <= kLinearTolMm || angle_rad > 2.0 * kPi + kLinearTolMm) {
            set_status(status, ShimErrorCode::InvalidInput, "revolve angle_rad must be in (1e-6, 2*pi + 1e-6]");
            return nullptr;
        }
        if (!is_finite_vec3(axis_origin) || !is_finite_vec3(axis_dir)) {
            set_status(status, ShimErrorCode::InvalidInput, "revolve axis contains non-finite coordinates");
            return nullptr;
        }

        gp_Vec dir_vec(axis_dir[0], axis_dir[1], axis_dir[2]);
        if (dir_vec.Magnitude() <= 1e-9) {
            set_status(status, ShimErrorCode::InvalidInput, "revolve axis_dir must have non-zero length");
            return nullptr;
        }
        dir_vec.Normalize();

        TopoDS_Face face;
        std::vector<TaggedFaceEdge> tagged_edges;
        if (!build_planar_face(plane, profile, face, tagged_edges, status)) {
            return nullptr;
        }

        const gp_Ax1 ax1(
            gp_Pnt(axis_origin[0], axis_origin[1], axis_origin[2]),
            gp_Dir(dir_vec));
        const bool is_full = angle_rad >= 2.0 * kPi - kLinearTolMm;
        const double clamped_angle = std::min(angle_rad, 2.0 * kPi);

        std::unique_ptr<BRepPrimAPI_MakeRevol> revol = is_full
            ? std::make_unique<BRepPrimAPI_MakeRevol>(face, ax1, true)
            : std::make_unique<BRepPrimAPI_MakeRevol>(face, ax1, clamped_angle, true);

        revol->Build();
        if (!revol->IsDone()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepPrimAPI_MakeRevol failed");
            return nullptr;
        }

        TopoDS_Shape result = revol->Shape();
        if (!ensure_positive_solid_and_valid(result, "BRepPrimAPI_MakeRevol produced an invalid shape", status)) {
            return nullptr;
        }

        ShapeIndexedMap out_faces;
        TopExp::MapShapes(result, TopAbs_FACE, out_faces);
        if (out_faces.Extent() == 0) {
            set_status(status, ShimErrorCode::EmptyShape, "revolve produced zero faces");
            return nullptr;
        }

        std::vector<bool> seen(static_cast<std::size_t>(out_faces.Extent()), false);
        if (!is_full) {
            push_origin_faces(
                revol->FirstShape(),
                out_faces,
                ShimFaceOriginKind::RevolveStartCap,
                0,
                0,
                seen,
                out_origins);
            push_origin_faces(
                revol->LastShape(),
                out_faces,
                ShimFaceOriginKind::RevolveEndCap,
                0,
                0,
                seen,
                out_origins);
        }
        for (const TaggedFaceEdge& te : tagged_edges) {
            push_origin_faces_from_list(
                revol->Generated(te.edge),
                out_faces,
                ShimFaceOriginKind::RevolveSide,
                te.entity_id,
                te.seg_idx,
                seen,
                out_origins);
        }

        return std::make_unique<OcctShapeWrap>(OcctShapeWrap{std::move(result)});
    SHIM_TRY_END(status)
    return nullptr;
}

std::unique_ptr<OcctShapeWrap> boolean_op(
    const OcctShapeWrap& base,
    const OcctShapeWrap& tool,
    ShimBooleanOp op,
    rust::Vec<ShimHistoryEntry>& out_base_history,
    rust::Vec<ShimHistoryEntry>& out_tool_history,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_base_history.clear();
    out_tool_history.clear();

    SHIM_TRY_BEGIN
        if (base.shape.IsNull() || tool.shape.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "boolean operation requires non-empty base and tool shapes");
            return nullptr;
        }

        ShapeIndexedMap base_faces;
        TopExp::MapShapes(base.shape, TopAbs_FACE, base_faces);
        ShapeIndexedMap tool_faces;
        TopExp::MapShapes(tool.shape, TopAbs_FACE, tool_faces);
        if (base_faces.Extent() == 0 || tool_faces.Extent() == 0) {
            set_status(status, ShimErrorCode::EmptyShape, "boolean base and tool shapes must contain faces");
            return nullptr;
        }

        std::unique_ptr<BRepAlgoAPI_BooleanOperation> builder;
        switch (op) {
        case ShimBooleanOp::Fuse:
            builder = std::make_unique<BRepAlgoAPI_Fuse>(base.shape, tool.shape);
            break;
        case ShimBooleanOp::Cut:
            builder = std::make_unique<BRepAlgoAPI_Cut>(base.shape, tool.shape);
            break;
        case ShimBooleanOp::Common:
            builder = std::make_unique<BRepAlgoAPI_Common>(base.shape, tool.shape);
            break;
        }

        builder->SetFuzzyValue(kBooleanFuzzyMm);
        builder->Build();
        if (!builder->IsDone()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepAlgoAPI boolean operation failed");
            return nullptr;
        }

        TopoDS_Shape result = builder->Shape();
        if (!ensure_positive_solid_and_valid(result, "BRepAlgoAPI boolean produced an invalid shape", status)) {
            return nullptr;
        }

        ShapeIndexedMap output_faces;
        TopExp::MapShapes(result, TopAbs_FACE, output_faces);
        if (output_faces.Extent() == 0) {
            set_status(status, ShimErrorCode::EmptyShape, "boolean operation produced zero faces");
            return nullptr;
        }

        extract_face_history(*builder, base_faces, output_faces, true, out_base_history);
        extract_face_history(*builder, tool_faces, output_faces, true, out_tool_history);

        return std::make_unique<OcctShapeWrap>(OcctShapeWrap{std::move(result)});
    SHIM_TRY_END(status)
    return nullptr;
}

std::unique_ptr<OcctShapeWrap> fillet_edges(
    const OcctShapeWrap& input,
    rust::Slice<const std::uint32_t> edge_indices,
    double radius,
    rust::Vec<ShimHistoryEntry>& out_face_history,
    rust::Vec<ShimEdgeHistoryEntry>& out_edge_history,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_face_history.clear();
    out_edge_history.clear();

    SHIM_TRY_BEGIN
        if (!std::isfinite(radius) || radius < kLinearTolMm) {
            set_status(status, ShimErrorCode::InvalidInput, "fillet radius must be finite and >= 1e-6 mm");
            return nullptr;
        }

        ShapeIndexedMap input_faces;
        ShapeIndexedMap input_edges;
        std::vector<TopoDS_Edge> selected_edges;
        if (!prepare_selected_edges(input, edge_indices, input_faces, input_edges, selected_edges, status)) {
            return nullptr;
        }

        ShapeIndexedMap input_vertices;
        TopExp::MapShapes(input.shape, TopAbs_VERTEX, input_vertices);
        ShapeAncestorsMap edge_to_faces;
        TopExp::MapShapesAndAncestors(input.shape, TopAbs_EDGE, TopAbs_FACE, edge_to_faces);
        ShapeAncestorsMap vertex_to_faces;
        TopExp::MapShapesAndAncestors(input.shape, TopAbs_VERTEX, TopAbs_FACE, vertex_to_faces);

        BRepFilletAPI_MakeFillet builder(input.shape);
        for (const TopoDS_Edge& edge : selected_edges) {
            builder.Add(radius, edge);
        }
        builder.Build();
        if (!builder.IsDone() || builder.NbFaultyContours() > 0 || builder.NbFaultyVertices() > 0) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepFilletAPI_MakeFillet failed on selected edges");
            return nullptr;
        }

        TopoDS_Shape result = builder.Shape();
        if (!finalize_local_op_with_history(
                builder,
                result,
                input_faces,
                input_edges,
                edge_to_faces,
                input_vertices,
                vertex_to_faces,
                out_face_history,
                out_edge_history,
                "BRepFilletAPI_MakeFillet produced an invalid shape",
                status)) {
            return nullptr;
        }

        return std::make_unique<OcctShapeWrap>(OcctShapeWrap{std::move(result)});
    SHIM_TRY_END(status)
    return nullptr;
}

std::unique_ptr<OcctShapeWrap> chamfer_edges(
    const OcctShapeWrap& input,
    rust::Slice<const std::uint32_t> edge_indices,
    double dist1,
    double dist2,
    rust::Vec<ShimHistoryEntry>& out_face_history,
    rust::Vec<ShimEdgeHistoryEntry>& out_edge_history,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_face_history.clear();
    out_edge_history.clear();

    SHIM_TRY_BEGIN
        if (!std::isfinite(dist1) || !std::isfinite(dist2) ||
            dist1 < kLinearTolMm || dist2 < kLinearTolMm) {
            set_status(status, ShimErrorCode::InvalidInput, "chamfer distances must be finite and >= 1e-6 mm");
            return nullptr;
        }

        ShapeIndexedMap input_faces;
        ShapeIndexedMap input_edges;
        std::vector<TopoDS_Edge> selected_edges;
        if (!prepare_selected_edges(input, edge_indices, input_faces, input_edges, selected_edges, status)) {
            return nullptr;
        }

        ShapeIndexedMap input_vertices;
        TopExp::MapShapes(input.shape, TopAbs_VERTEX, input_vertices);
        ShapeAncestorsMap edge_to_faces;
        TopExp::MapShapesAndAncestors(input.shape, TopAbs_EDGE, TopAbs_FACE, edge_to_faces);
        ShapeAncestorsMap vertex_to_faces;
        TopExp::MapShapesAndAncestors(input.shape, TopAbs_VERTEX, TopAbs_FACE, vertex_to_faces);

        BRepFilletAPI_MakeChamfer builder(input.shape);
        const bool is_symmetric = std::abs(dist1 - dist2) < kAngularTolRad;
        for (const TopoDS_Edge& edge : selected_edges) {
            if (is_symmetric) {
                builder.Add(dist1, edge);
            } else {
                if (!edge_to_faces.Contains(edge) || edge_to_faces.FindFromKey(edge).IsEmpty()) {
                    set_status(
                        status,
                        ShimErrorCode::InvalidInput,
                        "asymmetric chamfer requires an edge with an adjacent face");
                    return nullptr;
                }
                const TopoDS_Face& first_face = TopoDS::Face(edge_to_faces.FindFromKey(edge).First());
                builder.Add(dist1, dist2, edge, first_face);
            }
        }
        builder.Build();
        if (!builder.IsDone()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepFilletAPI_MakeChamfer failed on selected edges");
            return nullptr;
        }

        TopoDS_Shape result = builder.Shape();
        if (!finalize_local_op_with_history(
                builder,
                result,
                input_faces,
                input_edges,
                edge_to_faces,
                input_vertices,
                vertex_to_faces,
                out_face_history,
                out_edge_history,
                "BRepFilletAPI_MakeChamfer produced an invalid shape",
                status)) {
            return nullptr;
        }

        return std::make_unique<OcctShapeWrap>(OcctShapeWrap{std::move(result)});
    SHIM_TRY_END(status)
    return nullptr;
}

} // namespace cad::occt_shim
