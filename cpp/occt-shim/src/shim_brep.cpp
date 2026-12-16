#include "cad-kernel-occt/src/ffi.rs.h"
#include "shim_brep.hpp"
#include "shim_common.hpp"

#include <BRepAdaptor_Curve.hxx>
#include <BRepBuilderAPI_MakeShape.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepFilletAPI_MakeFillet.hxx>
#include <BRepGProp.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepPrimAPI_MakeBox.hxx>
#include <BRep_Tool.hxx>
#include <GCPnts_UniformDeflection.hxx>
#include <GProp_GProps.hxx>
#include <IFSelect_ReturnStatus.hxx>
#include <Interface_Static.hxx>
#include <Message.hxx>
#include <Message_Gravity.hxx>
#include <Message_Messenger.hxx>
#include <Message_PrinterOStream.hxx>
#include <NCollection_IndexedDataMap.hxx>
#include <NCollection_IndexedMap.hxx>
#include <NCollection_List.hxx>
#include <Poly.hxx>
#include <Poly_Triangle.hxx>
#include <Poly_Triangulation.hxx>
#include <Precision.hxx>
#include <STEPControl_Controller.hxx>
#include <STEPControl_Reader.hxx>
#include <STEPControl_StepModelType.hxx>
#include <STEPControl_Writer.hxx>
#include <TopAbs_Orientation.hxx>
#include <TopAbs_ShapeEnum.hxx>
#include <TopExp.hxx>
#include <TopLoc_Location.hxx>
#include <TopTools_ShapeMapHasher.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <gp_Pnt.hxx>
#include <gp_Trsf.hxx>
#include <gp_Vec.hxx>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <filesystem>
#include <mutex>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace cad::occt_shim {

namespace {

std::mutex& step_io_mutex() noexcept {
    static std::mutex mutex;
    return mutex;
}

bool find_first_adjacent_face_index(
    const TopoDS_Shape& subshape,
    const ShapeAncestorsMap& ancestors,
    const ShapeIndexedMap& input_faces,
    std::uint32_t& out_face_index) {
    if (!ancestors.Contains(subshape)) {
        return false;
    }
    const NCollection_List<TopoDS_Shape>& adj_faces = ancestors.FindFromKey(subshape);
    for (const TopoDS_Shape& face : adj_faces) {
        const int face_idx = input_faces.FindIndex(face);
        if (face_idx > 0) {
            out_face_index = static_cast<std::uint32_t>(face_idx - 1);
            return true;
        }
    }
    return false;
}

} // namespace

void ensure_occt_stdio_hygiene() noexcept {
    static std::once_flag flag;
    std::call_once(flag, []() noexcept {
        try {
            const opencascade::handle<Message_Messenger>& messenger = Message::DefaultMessenger();
            if (!messenger.IsNull()) {
                messenger->ChangePrinters().Clear();
                opencascade::handle<Message_PrinterOStream> err_printer =
                    new Message_PrinterOStream("cerr", false, Message_Warning);
                err_printer->SetToColorize(false);
                messenger->AddPrinter(err_printer);
            }
        } catch (...) {
        }
    });
}

std::vector<std::uint32_t> collect_mapped_shape_indices(
    const NCollection_List<TopoDS_Shape>& shapes,
    const ShapeIndexedMap& output_map,
    TopAbs_ShapeEnum expected_type) {
    std::vector<std::uint32_t> indices;
    for (const TopoDS_Shape& item : shapes) {
        if (item.ShapeType() != expected_type) {
            continue;
        }
        const int out_idx = output_map.FindIndex(item);
        if (out_idx > 0) {
            const auto zero_idx = static_cast<std::uint32_t>(out_idx - 1);
            if (std::find(indices.begin(), indices.end(), zero_idx) == indices.end()) {
                indices.push_back(zero_idx);
            }
        }
    }
    return indices;
}

void extract_face_history(
    BRepBuilderAPI_MakeShape& builder,
    const ShapeIndexedMap& input_faces,
    const ShapeIndexedMap& output_faces,
    bool include_unmodified_identity,
    rust::Vec<ShimHistoryEntry>& out_history) {
    for (int i = 1; i <= input_faces.Extent(); ++i) {
        const TopoDS_Shape& in_face = input_faces(i);
        const auto src_idx = static_cast<std::uint32_t>(i - 1);

        if (builder.IsDeleted(in_face)) {
            ShimHistoryEntry entry{};
            entry.kind = ShimHistoryKind::Deleted;
            entry.source_face_index = src_idx;
            out_history.push_back(std::move(entry));
            continue;
        }

        auto modified = collect_mapped_shape_indices(builder.Modified(in_face), output_faces, TopAbs_FACE);
        if (modified.empty() && include_unmodified_identity) {
            const int out_idx = output_faces.FindIndex(in_face);
            if (out_idx > 0) {
                modified.push_back(static_cast<std::uint32_t>(out_idx - 1));
            }
        }
        if (!modified.empty()) {
            ShimHistoryEntry entry{};
            entry.kind = ShimHistoryKind::Modified;
            entry.source_face_index = src_idx;
            for (const std::uint32_t target : modified) {
                entry.target_face_indices.push_back(target);
            }
            out_history.push_back(std::move(entry));
        }

        const auto generated_from_face =
            collect_mapped_shape_indices(builder.Generated(in_face), output_faces, TopAbs_FACE);
        if (!generated_from_face.empty()) {
            ShimHistoryEntry entry{};
            entry.kind = ShimHistoryKind::Generated;
            entry.source_face_index = src_idx;
            for (const std::uint32_t target : generated_from_face) {
                entry.target_face_indices.push_back(target);
            }
            out_history.push_back(std::move(entry));
        }
    }
}

void append_generated_face_entries_from_subshapes(
    BRepBuilderAPI_MakeShape& builder,
    const ShapeIndexedMap& subshapes,
    const ShapeAncestorsMap& subshape_to_faces,
    const ShapeIndexedMap& input_faces,
    const ShapeIndexedMap& output_faces,
    rust::Vec<ShimHistoryEntry>& out_history) {
    for (int i = 1; i <= subshapes.Extent(); ++i) {
        const TopoDS_Shape& sub = subshapes(i);
        const auto generated =
            collect_mapped_shape_indices(builder.Generated(sub), output_faces, TopAbs_FACE);
        if (generated.empty()) {
            continue;
        }
        std::uint32_t source_face_index = 0;
        if (!find_first_adjacent_face_index(sub, subshape_to_faces, input_faces, source_face_index)) {
            continue;
        }
        ShimHistoryEntry entry{};
        entry.kind = ShimHistoryKind::Generated;
        entry.source_face_index = source_face_index;
        for (const std::uint32_t target : generated) {
            entry.target_face_indices.push_back(target);
        }
        out_history.push_back(std::move(entry));
    }
}

std::unique_ptr<OcctShapeWrap> make_box(
    double dx,
    double dy,
    double dz,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    SHIM_TRY_BEGIN
        if (!std::isfinite(dx) || !std::isfinite(dy) || !std::isfinite(dz) ||
            dx <= 0.0 || dy <= 0.0 || dz <= 0.0) {
            set_status(status, ShimErrorCode::InvalidInput, "box dimensions dx, dy, dz must be finite and > 0");
            return nullptr;
        }
        if (dx <= Precision::Confusion() || dy <= Precision::Confusion() || dz <= Precision::Confusion()) {
            set_status(status, ShimErrorCode::InvalidInput, "box dimensions must exceed OCCT geometric confusion tolerance");
            return nullptr;
        }

        BRepPrimAPI_MakeBox builder(dx, dy, dz);
        builder.Build();
        if (!builder.IsDone()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepPrimAPI_MakeBox failed");
            return nullptr;
        }

        TopoDS_Shape result = builder.Shape();
        if (result.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "BRepPrimAPI_MakeBox produced a null shape");
            return nullptr;
        }

        BRepCheck_Analyzer analyzer(result);
        if (!analyzer.IsValid()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepPrimAPI_MakeBox produced an invalid B-Rep shape");
            return nullptr;
        }

        return std::make_unique<OcctShapeWrap>(OcctShapeWrap{std::move(result)});
    SHIM_TRY_END(status)
    return nullptr;
}

std::unique_ptr<OcctShapeWrap> fillet_all_edges(
    const OcctShapeWrap& input,
    double radius,
    rust::Vec<ShimHistoryEntry>& out_history,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_history.clear();
    SHIM_TRY_BEGIN
        if (input.shape.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "cannot fillet an empty shape");
            return nullptr;
        }
        if (!std::isfinite(radius) || radius <= 0.0) {
            set_status(status, ShimErrorCode::InvalidInput, "fillet radius must be finite and > 0");
            return nullptr;
        }
        if (radius <= Precision::Confusion()) {
            set_status(status, ShimErrorCode::InvalidInput, "fillet radius must exceed OCCT geometric confusion tolerance");
            return nullptr;
        }

        ShapeIndexedMap input_faces;
        TopExp::MapShapes(input.shape, TopAbs_FACE, input_faces);
        if (input_faces.Extent() == 0) {
            set_status(status, ShimErrorCode::EmptyShape, "input shape contains no faces");
            return nullptr;
        }

        ShapeIndexedMap input_edges;
        TopExp::MapShapes(input.shape, TopAbs_EDGE, input_edges);
        if (input_edges.Extent() == 0) {
            set_status(status, ShimErrorCode::InvalidInput, "input shape contains no edges to fillet");
            return nullptr;
        }

        ShapeIndexedMap input_vertices;
        TopExp::MapShapes(input.shape, TopAbs_VERTEX, input_vertices);

        ShapeAncestorsMap edge_to_faces;
        TopExp::MapShapesAndAncestors(input.shape, TopAbs_EDGE, TopAbs_FACE, edge_to_faces);

        ShapeAncestorsMap vertex_to_faces;
        TopExp::MapShapesAndAncestors(input.shape, TopAbs_VERTEX, TopAbs_FACE, vertex_to_faces);

        BRepFilletAPI_MakeFillet builder(input.shape);
        int added_edges = 0;
        for (int i = 1; i <= input_edges.Extent(); ++i) {
            const TopoDS_Edge& edge = TopoDS::Edge(input_edges(i));
            if (!BRep_Tool::Degenerated(edge)) {
                builder.Add(radius, edge);
                ++added_edges;
            }
        }
        if (added_edges == 0) {
            set_status(status, ShimErrorCode::InvalidInput, "shape has no non-degenerated edges to fillet");
            return nullptr;
        }

        builder.Build();
        if (!builder.IsDone() || builder.NbFaultyContours() > 0 || builder.NbFaultyVertices() > 0) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepFilletAPI_MakeFillet failed to build valid fillets");
            return nullptr;
        }

        TopoDS_Shape result = builder.Shape();
        if (result.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "BRepFilletAPI_MakeFillet produced a null shape");
            return nullptr;
        }

        BRepCheck_Analyzer analyzer(result);
        if (!analyzer.IsValid()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepFilletAPI_MakeFillet produced an invalid B-Rep shape");
            return nullptr;
        }

        ShapeIndexedMap output_faces;
        TopExp::MapShapes(result, TopAbs_FACE, output_faces);
        if (output_faces.Extent() == 0) {
            set_status(status, ShimErrorCode::EmptyShape, "fillet produced a shape with zero faces");
            return nullptr;
        }

        extract_face_history(builder, input_faces, output_faces, false, out_history);
        append_generated_face_entries_from_subshapes(
            builder, input_edges, edge_to_faces, input_faces, output_faces, out_history);
        append_generated_face_entries_from_subshapes(
            builder, input_vertices, vertex_to_faces, input_faces, output_faces, out_history);

        return std::make_unique<OcctShapeWrap>(OcctShapeWrap{std::move(result)});
    SHIM_TRY_END(status)
    return nullptr;
}

void tessellate(
    const OcctShapeWrap& input,
    double linear_deflection,
    double angular_deflection_rad,
    ShimMeshData& out_mesh,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_mesh.positions.clear();
    out_mesh.normals.clear();
    out_mesh.indices.clear();
    out_mesh.face_ranges.clear();
    out_mesh.edge_polylines.clear();

    SHIM_TRY_BEGIN
        if (input.shape.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "cannot tessellate an empty shape");
            return;
        }
        if (!std::isfinite(linear_deflection) || linear_deflection <= 0.0 ||
            !std::isfinite(angular_deflection_rad) || angular_deflection_rad <= 0.0) {
            set_status(status, ShimErrorCode::InvalidInput, "tessellation deflections must be finite and > 0");
            return;
        }
        if (linear_deflection < Precision::Confusion() || angular_deflection_rad < Precision::Angular()) {
            set_status(status, ShimErrorCode::InvalidInput, "tessellation deflections are below OCCT tolerances");
            return;
        }

        BRepMesh_IncrementalMesh mesher(
            input.shape,
            linear_deflection,
            false,
            angular_deflection_rad,
            true);
        if (!mesher.IsDone()) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepMesh_IncrementalMesh failed");
            return;
        }

        ShapeIndexedMap faces;
        TopExp::MapShapes(input.shape, TopAbs_FACE, faces);
        if (faces.Extent() == 0) {
            set_status(status, ShimErrorCode::EmptyShape, "shape has no faces to tessellate");
            return;
        }

        for (int f = 1; f <= faces.Extent(); ++f) {
            const TopoDS_Face& face = TopoDS::Face(faces(f));
            TopLoc_Location loc;
            opencascade::handle<Poly_Triangulation> tri = BRep_Tool::Triangulation(face, loc);

            const auto start_tri = static_cast<std::uint32_t>(out_mesh.indices.size() / 3);
            std::uint32_t tri_count = 0;

            if (!tri.IsNull() && tri->NbNodes() > 0 && tri->NbTriangles() > 0) {
                if (!tri->HasNormals()) {
                    Poly::ComputeNormals(tri);
                }

                const gp_Trsf& trsf = loc.Transformation();
                const bool flip_orientation = face.Orientation() == TopAbs_REVERSED;
                const bool reversed_winding = flip_orientation != trsf.IsNegative();
                const auto base_vertex = static_cast<std::uint32_t>(out_mesh.positions.size() / 3);
                const int nb_nodes = tri->NbNodes();

                for (int i = 1; i <= nb_nodes; ++i) {
                    const gp_Pnt p = tri->Node(i).Transformed(trsf);
                    out_mesh.positions.push_back(static_cast<float>(p.X()));
                    out_mesh.positions.push_back(static_cast<float>(p.Y()));
                    out_mesh.positions.push_back(static_cast<float>(p.Z()));

                    NCollection_Vec3<float> nv(0.0f, 0.0f, 1.0f);
                    if (tri->HasNormals()) {
                        tri->Normal(i, nv);
                    }
                    gp_Vec normal(nv.x(), nv.y(), nv.z());
                    normal.Transform(trsf);
                    if (flip_orientation) {
                        normal.Reverse();
                    }
                    const double mag = normal.Magnitude();
                    if (mag > 1e-12 && std::isfinite(mag)) {
                        normal.Divide(mag);
                    } else {
                        normal.SetCoord(0.0, 0.0, 1.0);
                    }

                    out_mesh.normals.push_back(static_cast<float>(normal.X()));
                    out_mesh.normals.push_back(static_cast<float>(normal.Y()));
                    out_mesh.normals.push_back(static_cast<float>(normal.Z()));
                }

                const int nb_tris = tri->NbTriangles();
                for (int t = 1; t <= nb_tris; ++t) {
                    int n1 = 0;
                    int n2 = 0;
                    int n3 = 0;
                    tri->Triangle(t).Get(n1, n2, n3);
                    if (n1 < 1 || n1 > nb_nodes || n2 < 1 || n2 > nb_nodes || n3 < 1 || n3 > nb_nodes) {
                        set_status(status, ShimErrorCode::OcctFailure, "triangulation contains out-of-range node index");
                        return;
                    }
                    if (reversed_winding) {
                        std::swap(n2, n3);
                    }
                    out_mesh.indices.push_back(base_vertex + static_cast<std::uint32_t>(n1 - 1));
                    out_mesh.indices.push_back(base_vertex + static_cast<std::uint32_t>(n2 - 1));
                    out_mesh.indices.push_back(base_vertex + static_cast<std::uint32_t>(n3 - 1));
                    ++tri_count;
                }
            }

            ShimFaceRange range{};
            range.face_index = static_cast<std::uint32_t>(f - 1);
            range.start_tri = start_tri;
            range.tri_count = tri_count;
            out_mesh.face_ranges.push_back(range);
        }

        ShapeIndexedMap edges;
        TopExp::MapShapes(input.shape, TopAbs_EDGE, edges);
        for (int e = 1; e <= edges.Extent(); ++e) {
            const TopoDS_Edge& edge = TopoDS::Edge(edges(e));
            if (BRep_Tool::Degenerated(edge) || !BRep_Tool::IsGeometric(edge)) {
                continue;
            }

            BRepAdaptor_Curve curve(edge);
            GCPnts_UniformDeflection discretizer(curve, linear_deflection, true);

            rust::Vec<float> points;
            if (discretizer.IsDone() && discretizer.NbPoints() >= 2) {
                for (int p_idx = 1; p_idx <= discretizer.NbPoints(); ++p_idx) {
                    const gp_Pnt pt = discretizer.Value(p_idx);
                    points.push_back(static_cast<float>(pt.X()));
                    points.push_back(static_cast<float>(pt.Y()));
                    points.push_back(static_cast<float>(pt.Z()));
                }
            } else {
                const double first = curve.FirstParameter();
                const double last = curve.LastParameter();
                if (std::isfinite(first) && std::isfinite(last)) {
                    const gp_Pnt p0 = curve.Value(first);
                    const gp_Pnt p1 = curve.Value(last);
                    points.push_back(static_cast<float>(p0.X()));
                    points.push_back(static_cast<float>(p0.Y()));
                    points.push_back(static_cast<float>(p0.Z()));
                    points.push_back(static_cast<float>(p1.X()));
                    points.push_back(static_cast<float>(p1.Y()));
                    points.push_back(static_cast<float>(p1.Z()));
                }
            }

            if (!points.empty()) {
                ShimEdgePolyline poly{};
                poly.edge_index = static_cast<std::uint32_t>(e - 1);
                poly.points = std::move(points);
                out_mesh.edge_polylines.push_back(std::move(poly));
            }
        }
    SHIM_TRY_END(status)
}

void export_step(
    const OcctShapeWrap& input,
    rust::Str path,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    SHIM_TRY_BEGIN
        if (input.shape.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "cannot export an empty shape to STEP");
            return;
        }
        if (path.empty()) {
            set_status(status, ShimErrorCode::InvalidInput, "STEP export path cannot be empty");
            return;
        }

        const std::string path_str(path.data(), path.size());
        std::lock_guard<std::mutex> lock(step_io_mutex());
        STEPControl_Controller::Init();
        Interface_Static::SetCVal("write.step.unit", "MM");

        STEPControl_Writer writer;
        const IFSelect_ReturnStatus tr_status = writer.Transfer(input.shape, STEPControl_AsIs);
        if (tr_status != IFSelect_RetDone) {
            set_status(status, ShimErrorCode::OcctFailure, "STEPControl_Writer::Transfer failed");
            return;
        }

        const IFSelect_ReturnStatus wr_status = writer.Write(path_str.c_str());
        if (wr_status != IFSelect_RetDone) {
            set_status(status, ShimErrorCode::IoError, "STEPControl_Writer::Write failed");
            return;
        }
    SHIM_TRY_END(status)
}

std::unique_ptr<OcctShapeWrap> import_step(
    rust::Str path,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    SHIM_TRY_BEGIN
        if (path.empty()) {
            set_status(status, ShimErrorCode::InvalidInput, "STEP import path cannot be empty");
            return nullptr;
        }

        const std::string path_str(path.data(), path.size());
        const std::filesystem::path fs_path(
            std::u8string_view(
                reinterpret_cast<const char8_t*>(path_str.data()),
                path_str.size()));
        std::error_code ec;
        if (!std::filesystem::exists(fs_path, ec) || ec) {
            set_status(status, ShimErrorCode::IoError, "STEP file does not exist or cannot be accessed");
            return nullptr;
        }

        std::lock_guard<std::mutex> lock(step_io_mutex());
        STEPControl_Controller::Init();

        STEPControl_Reader reader;
        const IFSelect_ReturnStatus read_status = reader.ReadFile(path_str.c_str());
        if (read_status != IFSelect_RetDone) {
            set_status(status, ShimErrorCode::IoError, "STEPControl_Reader::ReadFile failed");
            return nullptr;
        }

        const int nb_roots = reader.TransferRoots();
        if (nb_roots <= 0 || reader.NbShapes() <= 0) {
            set_status(status, ShimErrorCode::EmptyShape, "STEP file transferred zero shapes");
            return nullptr;
        }

        TopoDS_Shape result = reader.OneShape();
        if (result.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "STEPControl_Reader produced a null shape");
            return nullptr;
        }

        return std::make_unique<OcctShapeWrap>(OcctShapeWrap{std::move(result)});
    SHIM_TRY_END(status)
    return nullptr;
}

double shape_volume(
    const OcctShapeWrap& input,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    SHIM_TRY_BEGIN
        if (input.shape.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "cannot compute volume of an empty shape");
            return 0.0;
        }
        GProp_GProps props;
        BRepGProp::VolumeProperties(input.shape, props);
        return props.Mass();
    SHIM_TRY_END(status)
    return 0.0;
}

std::size_t shape_face_count(const OcctShapeWrap& input) noexcept {
    try {
        OCC_CATCH_SIGNALS
        if (input.shape.IsNull()) {
            return 0;
        }
        ShapeIndexedMap faces;
        TopExp::MapShapes(input.shape, TopAbs_FACE, faces);
        return static_cast<std::size_t>(faces.Extent());
    } catch (...) {
        return 0;
    }
}

std::size_t shape_edge_count(const OcctShapeWrap& input) noexcept {
    try {
        OCC_CATCH_SIGNALS
        if (input.shape.IsNull()) {
            return 0;
        }
        ShapeIndexedMap edges;
        TopExp::MapShapes(input.shape, TopAbs_EDGE, edges);
        return static_cast<std::size_t>(edges.Extent());
    } catch (...) {
        return 0;
    }
}

} // namespace cad::occt_shim
