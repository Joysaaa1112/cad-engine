#include "cad-kernel-occt/src/ffi.rs.h"
#include "shim_topology.hpp"
#include "shim_brep.hpp"
#include "shim_common.hpp"

#include <BRepAdaptor_Curve.hxx>
#include <BRepAdaptor_Surface.hxx>
#include <BRepBndLib.hxx>
#include <BRepExtrema_DistShapeShape.hxx>
#include <BRepGProp.hxx>
#include <BRepTools.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <GProp_GProps.hxx>
#include <Geom2d_Curve.hxx>
#include <GeomAbs_CurveType.hxx>
#include <GeomAbs_SurfaceType.hxx>
#include <Geom_Surface.hxx>
#include <Precision.hxx>
#include <ShapeAnalysis_Surface.hxx>
#include <TopAbs_Orientation.hxx>
#include <TopAbs_ShapeEnum.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Edge.hxx>
#include <TopoDS_Face.hxx>
#include <TopoDS_Vertex.hxx>
#include <gp_Circ.hxx>
#include <gp_Cone.hxx>
#include <gp_Cylinder.hxx>
#include <gp_Dir.hxx>
#include <gp_Elips.hxx>
#include <gp_Lin.hxx>
#include <gp_Pln.hxx>
#include <gp_Pnt.hxx>
#include <gp_Pnt2d.hxx>
#include <gp_Sphere.hxx>
#include <gp_Torus.hxx>
#include <gp_Vec.hxx>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <vector>

namespace cad::occt_shim {

namespace {

constexpr double kSmoothDihedralAngleRad = 1e-3;

std::array<double, 3> to_arr(const gp_Pnt& p) noexcept {
    return {p.X(), p.Y(), p.Z()};
}

std::array<double, 3> to_arr(const gp_Dir& d) noexcept {
    return {d.X(), d.Y(), d.Z()};
}

void extract_bbox(const TopoDS_Shape& shape, std::array<double, 3>& out_min, std::array<double, 3>& out_max) {
    Bnd_Box bbox;
    BRepBndLib::AddOptimal(shape, bbox, false, false);
    if (bbox.IsVoid() || bbox.IsWhole()) {
        out_min = {0.0, 0.0, 0.0};
        out_max = {0.0, 0.0, 0.0};
        return;
    }
    double xmin = 0.0, ymin = 0.0, zmin = 0.0;
    double xmax = 0.0, ymax = 0.0, zmax = 0.0;
    bbox.Get(xmin, ymin, zmin, xmax, ymax, zmax);
    out_min = {xmin, ymin, zmin};
    out_max = {xmax, ymax, zmax};
}

ShimSurfaceKind classify_surface(GeomAbs_SurfaceType t) noexcept {
    switch (t) {
    case GeomAbs_Plane:
        return ShimSurfaceKind::Plane;
    case GeomAbs_Cylinder:
        return ShimSurfaceKind::Cylinder;
    case GeomAbs_Cone:
        return ShimSurfaceKind::Cone;
    case GeomAbs_Sphere:
        return ShimSurfaceKind::Sphere;
    case GeomAbs_Torus:
        return ShimSurfaceKind::Torus;
    case GeomAbs_BSplineSurface:
    case GeomAbs_BezierSurface:
        return ShimSurfaceKind::BSpline;
    default:
        return ShimSurfaceKind::Other;
    }
}

ShimCurveKind classify_curve(GeomAbs_CurveType t) noexcept {
    switch (t) {
    case GeomAbs_Line:
        return ShimCurveKind::Line;
    case GeomAbs_Circle:
        return ShimCurveKind::Circle;
    case GeomAbs_Ellipse:
        return ShimCurveKind::Ellipse;
    case GeomAbs_BSplineCurve:
    case GeomAbs_BezierCurve:
        return ShimCurveKind::BSpline;
    default:
        return ShimCurveKind::Other;
    }
}

bool compute_face_normal_at_uv(
    const TopoDS_Face& face,
    const BRepAdaptor_Surface& surf,
    double u,
    double v,
    gp_Dir& out_normal) {
    gp_Pnt pt;
    gp_Vec d1u;
    gp_Vec d1v;
    surf.D1(u, v, pt, d1u, d1v);
    gp_Vec n = d1u.Crossed(d1v);
    if (n.Magnitude() <= 1e-12) {
        if (surf.GetType() == GeomAbs_Plane) {
            n = gp_Vec(surf.Plane().Axis().Direction());
        } else {
            return false;
        }
    }
    if (face.Orientation() == TopAbs_REVERSED) {
        n.Reverse();
    }
    out_normal = gp_Dir(n);
    return true;
}

bool find_edge_occurrence_in_face(
    const TopoDS_Face& face,
    const TopoDS_Edge& target_edge,
    TopoDS_Edge& out_edge_in_face,
    TopAbs_Orientation& out_wire_rel_orient) {
    for (TopExp_Explorer exp(face, TopAbs_EDGE); exp.More(); exp.Next()) {
        const TopoDS_Edge& candidate = TopoDS::Edge(exp.Current());
        if (candidate.IsSame(target_edge)) {
            out_edge_in_face = candidate;
            out_wire_rel_orient = candidate.Orientation();
            return true;
        }
    }
    return false;
}

bool compute_face_normal_at_edge_point(
    const TopoDS_Face& face,
    const TopoDS_Edge& edge_in_face,
    double edge_u,
    double edge_first,
    double edge_last,
    const gp_Pnt& edge_pt,
    gp_Dir& out_normal) {
    BRepAdaptor_Surface surf(face, false);
    if (surf.GetType() == GeomAbs_Plane) {
        return compute_face_normal_at_uv(face, surf, 0.0, 0.0, out_normal);
    }

    double f2d = 0.0;
    double l2d = 0.0;
    const opencascade::handle<Geom2d_Curve> pcurve =
        BRep_Tool::CurveOnSurface(edge_in_face, face, f2d, l2d);
    if (!pcurve.IsNull() && std::isfinite(f2d) && std::isfinite(l2d)) {
        const double denom = edge_last - edge_first;
        const double t_norm = std::abs(denom) > 1e-12 ? (edge_u - edge_first) / denom : 0.5;
        const double u2d = f2d + t_norm * (l2d - f2d);
        const gp_Pnt2d uv = pcurve->Value(u2d);
        if (surf.Value(uv.X(), uv.Y()).Distance(edge_pt) < 1e-2) {
            return compute_face_normal_at_uv(face, surf, uv.X(), uv.Y(), out_normal);
        }
    }

    const opencascade::handle<Geom_Surface> geom_surf = BRep_Tool::Surface(face);
    if (!geom_surf.IsNull()) {
        const gp_Pnt local_pt = edge_pt.Transformed(face.Location().Transformation().Inverted());
        ShapeAnalysis_Surface sas(geom_surf);
        const gp_Pnt2d uv = sas.ValueOfUV(local_pt, Precision::Confusion());
        return compute_face_normal_at_uv(face, surf, uv.X(), uv.Y(), out_normal);
    }
    return false;
}

ShimDihedralKind classify_edge_dihedral(
    const TopoDS_Edge& edge,
    double mid_u,
    double first_u,
    double last_u,
    const gp_Pnt& mid_pt,
    const gp_Vec& raw_tangent,
    const std::vector<int>& adj_face_indices,
    const ShapeIndexedMap& faces) {
    if (adj_face_indices.empty()) {
        return ShimDihedralKind::Boundary;
    }
    if (adj_face_indices.size() == 1) {
        const TopoDS_Face& f1 = TopoDS::Face(faces(adj_face_indices[0]));
        return BRep_Tool::IsClosed(edge, f1)
            ? ShimDihedralKind::Smooth
            : ShimDihedralKind::Boundary;
    }
    if (raw_tangent.Magnitude() <= 1e-12) {
        return ShimDihedralKind::Boundary;
    }

    const TopoDS_Face& f1 = TopoDS::Face(faces(adj_face_indices[0]));
    const TopoDS_Face& f2 = TopoDS::Face(faces(adj_face_indices[1]));

    TopoDS_Edge e_in_f1;
    TopAbs_Orientation e_rel_orient_f1 = TopAbs_FORWARD;
    if (!find_edge_occurrence_in_face(f1, edge, e_in_f1, e_rel_orient_f1)) {
        return ShimDihedralKind::Boundary;
    }

    TopoDS_Edge e_in_f2;
    TopAbs_Orientation e_rel_orient_f2 = TopAbs_FORWARD;
    if (!find_edge_occurrence_in_face(f2, edge, e_in_f2, e_rel_orient_f2)) {
        return ShimDihedralKind::Boundary;
    }

    gp_Dir n1;
    gp_Dir n2;
    if (!compute_face_normal_at_edge_point(f1, e_in_f1, mid_u, first_u, last_u, mid_pt, n1) ||
        !compute_face_normal_at_edge_point(f2, e_in_f2, mid_u, first_u, last_u, mid_pt, n2)) {
        return ShimDihedralKind::Boundary;
    }

    const double cos_ang = std::clamp(n1.Dot(n2), -1.0, 1.0);
    const double sin_ang = gp_Vec(n1).Crossed(gp_Vec(n2)).Magnitude();
    const double angle = std::atan2(sin_ang, cos_ang);
    if (angle < kSmoothDihedralAngleRad) {
        return ShimDihedralKind::Smooth;
    }

    gp_Vec t_wire = raw_tangent;
    if (e_rel_orient_f1 == TopAbs_REVERSED) {
        t_wire.Reverse();
    }
    const gp_Dir t_dir(t_wire);
    const gp_Vec inward_f1 = gp_Vec(n1).Crossed(gp_Vec(t_dir));
    return gp_Vec(n2).Dot(inward_f1) < 0.0
        ? ShimDihedralKind::Convex
        : ShimDihedralKind::Concave;
}

TopAbs_ShapeEnum to_topabs(ShimTopoKind kind) noexcept {
    switch (kind) {
    case ShimTopoKind::Face:
        return TopAbs_FACE;
    case ShimTopoKind::Edge:
        return TopAbs_EDGE;
    case ShimTopoKind::Vertex:
        return TopAbs_VERTEX;
    }
    return TopAbs_FACE;
}

} // namespace

void inspect_topology(
    const OcctShapeWrap& input,
    ShimShapeTopologyInfo& out_info,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_info.faces.clear();
    out_info.edges.clear();

    SHIM_TRY_BEGIN
        if (input.shape.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "cannot inspect topology of an empty shape");
            return;
        }

        ShapeIndexedMap faces;
        TopExp::MapShapes(input.shape, TopAbs_FACE, faces);
        ShapeIndexedMap edges;
        TopExp::MapShapes(input.shape, TopAbs_EDGE, edges);
        ShapeAncestorsMap edge_to_faces;
        TopExp::MapShapesAndAncestors(input.shape, TopAbs_EDGE, TopAbs_FACE, edge_to_faces);

        out_info.faces.reserve(static_cast<std::size_t>(faces.Extent()));
        for (int f = 1; f <= faces.Extent(); ++f) {
            const TopoDS_Face& face = TopoDS::Face(faces(f));
            BRepAdaptor_Surface surf(face, true);

            double u1 = 0.0, u2 = 0.0, v1 = 0.0, v2 = 0.0;
            BRepTools::UVBounds(face, u1, u2, v1, v2);
            const double u_mid = std::isfinite(u1) && std::isfinite(u2) ? 0.5 * (u1 + u2) : 0.0;
            const double v_mid = std::isfinite(v1) && std::isfinite(v2) ? 0.5 * (v1 + v2) : 0.0;

            GProp_GProps sprops;
            BRepGProp::SurfaceProperties(face, sprops);
            const double area = sprops.Mass();
            const gp_Pnt centroid = sprops.CentreOfMass();

            ShimFaceGeomInfo info{};
            info.face_index = static_cast<std::uint32_t>(f - 1);
            info.surface_kind = classify_surface(surf.GetType());
            info.centroid = to_arr(centroid);
            info.area = area;
            info.has_normal_or_axis = false;
            info.normal_or_axis = {0.0, 0.0, 0.0};
            info.has_radius = false;
            info.radius = 0.0;
            extract_bbox(face, info.bbox_min, info.bbox_max);

            switch (info.surface_kind) {
            case ShimSurfaceKind::Plane: {
                gp_Dir normal;
                if (compute_face_normal_at_uv(face, surf, u_mid, v_mid, normal)) {
                    info.normal_or_axis = to_arr(normal);
                    info.has_normal_or_axis = true;
                }
                break;
            }
            case ShimSurfaceKind::Cylinder: {
                const gp_Cylinder cyl = surf.Cylinder();
                info.normal_or_axis = to_arr(cyl.Axis().Direction());
                info.has_normal_or_axis = true;
                info.has_radius = true;
                info.radius = cyl.Radius();
                break;
            }
            case ShimSurfaceKind::Cone: {
                const gp_Cone cone = surf.Cone();
                info.normal_or_axis = to_arr(cone.Axis().Direction());
                info.has_normal_or_axis = true;
                const gp_Pnt mid_pt = surf.Value(u_mid, v_mid);
                info.has_radius = true;
                info.radius = gp_Lin(cone.Axis()).Distance(mid_pt);
                break;
            }
            case ShimSurfaceKind::Sphere: {
                const gp_Sphere sph = surf.Sphere();
                info.has_radius = true;
                info.radius = sph.Radius();
                break;
            }
            case ShimSurfaceKind::Torus: {
                const gp_Torus tor = surf.Torus();
                info.normal_or_axis = to_arr(tor.Axis().Direction());
                info.has_normal_or_axis = true;
                info.has_radius = true;
                info.radius = tor.MajorRadius();
                break;
            }
            case ShimSurfaceKind::BSpline:
            case ShimSurfaceKind::Other: {
                gp_Dir normal;
                if (compute_face_normal_at_uv(face, surf, u_mid, v_mid, normal)) {
                    info.normal_or_axis = to_arr(normal);
                    info.has_normal_or_axis = true;
                }
                break;
            }
            }

            out_info.faces.push_back(std::move(info));
        }

        out_info.edges.reserve(static_cast<std::size_t>(edges.Extent()));
        for (int e = 1; e <= edges.Extent(); ++e) {
            const TopoDS_Edge& edge = TopoDS::Edge(edges(e));

            std::vector<int> adj_one_based;
            if (edge_to_faces.Contains(edge)) {
                for (const TopoDS_Shape& adj_face : edge_to_faces.FindFromKey(edge)) {
                    const int f_idx = faces.FindIndex(adj_face);
                    if (f_idx > 0 &&
                        std::find(adj_one_based.begin(), adj_one_based.end(), f_idx) == adj_one_based.end()) {
                        adj_one_based.push_back(f_idx);
                    }
                }
            }

            ShimEdgeGeomInfo info{};
            info.edge_index = static_cast<std::uint32_t>(e - 1);
            info.curve_kind = ShimCurveKind::Other;
            info.direction_or_axis = {0.0, 0.0, 0.0};
            info.has_direction = false;
            info.midpoint = {0.0, 0.0, 0.0};
            info.length = 0.0;
            info.has_radius = false;
            info.radius = 0.0;
            info.dihedral = ShimDihedralKind::Boundary;
            for (const int f_idx : adj_one_based) {
                info.adjacent_faces.push_back(static_cast<std::uint32_t>(f_idx - 1));
            }
            extract_bbox(edge, info.bbox_min, info.bbox_max);

            if (!BRep_Tool::Degenerated(edge) && BRep_Tool::IsGeometric(edge)) {
                BRepAdaptor_Curve curve(edge);
                info.curve_kind = classify_curve(curve.GetType());

                GProp_GProps lprops;
                BRepGProp::LinearProperties(edge, lprops);
                info.length = lprops.Mass();

                const double first_u = curve.FirstParameter();
                const double last_u = curve.LastParameter();
                if (std::isfinite(first_u) && std::isfinite(last_u)) {
                    const double mid_u = 0.5 * (first_u + last_u);
                    gp_Pnt mid_pt;
                    gp_Vec tangent;
                    curve.D1(mid_u, mid_pt, tangent);
                    info.midpoint = to_arr(mid_pt);

                    switch (info.curve_kind) {
                    case ShimCurveKind::Circle: {
                        const gp_Circ circ = curve.Circle();
                        info.direction_or_axis = to_arr(circ.Axis().Direction());
                        info.has_direction = true;
                        info.has_radius = true;
                        info.radius = circ.Radius();
                        break;
                    }
                    case ShimCurveKind::Ellipse: {
                        const gp_Elips elips = curve.Ellipse();
                        info.direction_or_axis = to_arr(elips.Axis().Direction());
                        info.has_direction = true;
                        break;
                    }
                    case ShimCurveKind::Line:
                    case ShimCurveKind::BSpline:
                    case ShimCurveKind::Other: {
                        if (tangent.Magnitude() > 1e-12) {
                            info.direction_or_axis = to_arr(gp_Dir(tangent));
                            info.has_direction = true;
                        }
                        break;
                    }
                    }

                    info.dihedral = classify_edge_dihedral(
                        edge,
                        mid_u,
                        first_u,
                        last_u,
                        mid_pt,
                        tangent,
                        adj_one_based,
                        faces);
                }
            } else {
                const TopoDS_Vertex first_v = TopExp::FirstVertex(edge);
                if (!first_v.IsNull()) {
                    info.midpoint = to_arr(BRep_Tool::Pnt(first_v));
                }
            }

            out_info.edges.push_back(std::move(info));
        }
    SHIM_TRY_END(status)
}

void mass_properties(
    const OcctShapeWrap& input,
    ShimMassProperties& out_props,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_props = ShimMassProperties{};

    SHIM_TRY_BEGIN
        if (input.shape.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "cannot compute mass properties of an empty shape");
            return;
        }

        ShapeIndexedMap faces;
        TopExp::MapShapes(input.shape, TopAbs_FACE, faces);
        if (faces.Extent() == 0) {
            set_status(status, ShimErrorCode::EmptyShape, "shape has no faces for mass properties");
            return;
        }

        GProp_GProps vprops;
        BRepGProp::VolumeProperties(input.shape, vprops);
        GProp_GProps sprops;
        BRepGProp::SurfaceProperties(input.shape, sprops);

        out_props.volume_mm3 = vprops.Mass();
        out_props.surface_area_mm2 = sprops.Mass();
        const gp_Pnt centroid = std::abs(out_props.volume_mm3) > 1e-12
            ? vprops.CentreOfMass()
            : sprops.CentreOfMass();
        out_props.centroid = to_arr(centroid);
        extract_bbox(input.shape, out_props.bbox_min, out_props.bbox_max);
    SHIM_TRY_END(status)
}

void measure_distance(
    const OcctShapeWrap& input,
    ShimTopoKind kind_a,
    std::uint32_t idx_a,
    ShimTopoKind kind_b,
    std::uint32_t idx_b,
    ShimDistanceResult& out_result,
    ShimStatus& status) noexcept {
    clear_status(status);
    ensure_occt_stdio_hygiene();
    out_result = ShimDistanceResult{};

    SHIM_TRY_BEGIN
        if (input.shape.IsNull()) {
            set_status(status, ShimErrorCode::EmptyShape, "cannot measure distance on an empty shape");
            return;
        }

        ShapeIndexedMap map_a;
        TopExp::MapShapes(input.shape, to_topabs(kind_a), map_a);
        if (idx_a >= static_cast<std::uint32_t>(map_a.Extent())) {
            set_status(status, ShimErrorCode::InvalidInput, "first topology index out of range");
            return;
        }

        ShapeIndexedMap map_b;
        TopExp::MapShapes(input.shape, to_topabs(kind_b), map_b);
        if (idx_b >= static_cast<std::uint32_t>(map_b.Extent())) {
            set_status(status, ShimErrorCode::InvalidInput, "second topology index out of range");
            return;
        }

        const TopoDS_Shape& shape_a = map_a(static_cast<int>(idx_a) + 1);
        const TopoDS_Shape& shape_b = map_b(static_cast<int>(idx_b) + 1);

        BRepExtrema_DistShapeShape dist_calc;
        dist_calc.LoadS1(shape_a);
        dist_calc.LoadS2(shape_b);
        if (!dist_calc.Perform() || !dist_calc.IsDone() || dist_calc.NbSolution() <= 0) {
            set_status(status, ShimErrorCode::OcctFailure, "BRepExtrema_DistShapeShape failed to compute distance");
            return;
        }

        out_result.distance_mm = dist_calc.Value();
        out_result.point_a = to_arr(dist_calc.PointOnShape1(1));
        out_result.point_b = to_arr(dist_calc.PointOnShape2(1));
    SHIM_TRY_END(status)
}

} // namespace cad::occt_shim
