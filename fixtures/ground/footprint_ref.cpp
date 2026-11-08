// Reference values for Station's port of BASIR's footprint maths: BASIR's own code (types.hpp,
// geo.cpp, and hil_runner.cpp's patch sizing copied verbatim into basir_verbatim.inc).
#include <array>
#include <climits>
#include <cstdio>
#include <optional>
#include "basir/types.hpp"
#include "basir/geo.hpp"
#include "basir/config.hpp"
namespace basir { namespace log { template <class... A> void warn(const char*, A...) {} } }
namespace basir {
#include "basir_verbatim.inc"
// The corner rays of attitude_corner_footprint_m (same arithmetic), relative to the nadir point.
std::optional<std::array<std::array<double,2>,4>> corners_ne(const LensParams& lens, double agl, double roll_deg, double pitch_deg, double yaw_deg) {
    auto [fx_deg, fy_deg] = lens.effective_fov_xy_deg();
    const double tx = std::tan((fx_deg * M_PI / 180.0) / 2.0);
    const double ty = std::tan((fy_deg * M_PI / 180.0) / 2.0);
    const double roll = roll_deg * M_PI / 180.0, pitch = pitch_deg * M_PI / 180.0, yaw = yaw_deg * M_PI / 180.0;
    const double sr = std::sin(roll), cr = std::cos(roll), sp = std::sin(pitch), cp = std::cos(pitch), sy = std::sin(yaw), cy = std::cos(yaw);
    auto rotate_to_ned = [&](double x, double y, double z) {
        const double x1 = x; const double y1 = cr * y - sr * z; const double z1 = sr * y + cr * z;
        const double x2 = cp * x1 + sp * z1; const double y2 = y1; const double z2 = -sp * x1 + cp * z1;
        return std::array<double, 3>{ cy * x2 - sy * y2, sy * x2 + cy * y2, z2 };
    };
    std::array<std::array<double,2>,4> out{}; int k = 0;
    for (double sx : {-1.0, 1.0}) for (double sy_img : {-1.0, 1.0}) {
        const auto v = rotate_to_ned(sy_img * ty, sx * tx, 1.0);
        if (!std::isfinite(v[2]) || v[2] <= 1e-6) return std::nullopt;
        const double scale = agl / v[2];
        out[k++] = {scale * v[0], scale * v[1]};
    }
    return out;
}
}
using namespace basir;
static void one(const char* name, int w, int h, double dfov, double fx, double fy, double agl, double roll, double pitch, double yaw, double lat, bool last) {
    LensParams lens{w, h, dfov, fx, fy};
    auto [ex, ey] = lens.effective_fov_xy_deg();
    auto [gw, gh] = lens.ground_footprint_m(agl);
    auto ax = geo::optical_axis_ground_offset_ned_m(roll, pitch, yaw, agl);
    auto bb = attitude_corner_footprint_m(lens, agl, roll, pitch, yaw);
    auto cs = corners_ne(lens, agl, roll, pitch, yaw);
    MapLoaderConfig cfg; cfg.square_crop = true; cfg.crop_margin = 1.0; cfg.attitude_footprint_corners = true; cfg.max_patch_side_px = 3072;
    const double mpp = geo::meters_per_pixel(lat, 18, 256);
    auto ps = compute_patch_size(lens, agl, mpp, cfg, roll, pitch, yaw);
    std::printf("  {\"name\":\"%s\",\"w\":%d,\"h\":%d,\"dfov\":%.17g,\"fov_x\":%.17g,\"fov_y\":%.17g,\"agl\":%.17g,\"roll\":%.17g,\"pitch\":%.17g,\"yaw\":%.17g,\"lat\":%.17g,\n",
        name, w, h, dfov, fx, fy, agl, roll, pitch, yaw, lat);
    std::printf("   \"eff_fov\":[%.17g,%.17g],\"ground\":[%.17g,%.17g],", ex, ey, gw, gh);
    if (ax) std::printf("\"axis\":[%.17g,%.17g],", ax->first, ax->second); else std::printf("\"axis\":null,");
    if (bb) std::printf("\"bbox\":[%.17g,%.17g],", bb->first, bb->second); else std::printf("\"bbox\":null,");
    if (cs) { std::printf("\"corners\":["); for (int i = 0; i < 4; ++i) std::printf("%s[%.17g,%.17g]", i ? "," : "", (*cs)[i][0], (*cs)[i][1]); std::printf("],"); }
    else std::printf("\"corners\":null,");
    std::printf("\"mpp\":%.17g,\"patch_px\":[%d,%d]}%s\n", mpp, ps.width_px, ps.height_px, last ? "" : ",");
}
int main() {
    std::printf("{\"cases\":[\n");
    one("kashan_flight", 1456, 1088, 87.0, 74.5, 59.2, 812.3, 3.2, -1.7, 274.9, 33.95, false);
    one("desktop_loop", 1456, 1088, 93.0, 80.3, 64.5, 565.5, 0.5437, -0.5374, 79.297, 33.9015, false);
    one("no_dfov_default", 1080, 1920, 0.0, 85.1, 54.7, 300.0, -12.0, 8.0, 45.0, 32.6, false);
    one("steep_turn", 1456, 1088, 87.0, 74.5, 59.2, 150.0, 28.0, -14.0, 190.0, 33.9, false);
    one("heading_offset_180", 1456, 1088, 87.0, 74.5, 59.2, 812.3, 3.2, -1.7, 94.9, 33.95, false);
    one("ray_above_horizon", 1456, 1088, 87.0, 74.5, 59.2, 600.0, 80.0, 0.0, 0.0, 33.9, false);
    one("agl_too_low", 1456, 1088, 87.0, 74.5, 59.2, 0.05, 0.0, 0.0, 0.0, 33.9, false);
    one("big_patch_cap", 1456, 1088, 93.0, 80.3, 64.5, 2500.0, 5.0, 3.0, 10.0, 33.9, true);
    std::printf("],\n\"ned\":[");
    auto a = geo::ned_offset_to_latlon(33.9, 51.57, 123.4, -56.7);
    auto b = geo::ned_offset_to_latlon(-12.5, 130.1, -800.0, 950.25);
    std::printf("[33.9,51.57,123.4,-56.7,%.17g,%.17g],[-12.5,130.1,-800.0,950.25,%.17g,%.17g]]}\n", a.first, a.second, b.first, b.second);
}
