#!/bin/bash
# Rebuilds footprint_ref.json from BASIR's own code: include/basir/types.hpp (LensParams), src/geo.cpp,
# and the patch sizing of src/hil_runner.cpp copied verbatim (it sits in an anonymous namespace there).
#   fixtures/ground/footprint_ref.sh /path/to/moj/Basir_HIL
set -euo pipefail
B=${1:?BASIR source folder (moj/Basir_HIL)}
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
python3 - "$B/src/hil_runner.cpp" "$tmp/basir_verbatim.inc" <<'PY'
import sys
src = open(sys.argv[1]).read()
def grab(a, b):
    i = src.index(a); return src[i:src.index(b, i)]
parts = [grab("struct PatchSizingResult {", "struct CameraGsd {"),
         grab("int round_up_32(int v) {", "CameraGsd camera_gsd_from_lens("),
         grab("void apply_square_and_cap(PatchSizingResult& out", "// Whole factor m that divides"),
         grab("PatchSizingResult compute_patch_size(const LensParams& lens,", "} // namespace\n\n// ═══════════════════ MapLoaderWrapper")]
open(sys.argv[2], "w").write("\n".join(parts))
PY
g++ -std=c++17 -O2 -I"$B/include" -I"$tmp" -isystem /usr/include/opencv4 "$here/footprint_ref.cpp" "$B/src/geo.cpp" \
    -lopencv_core -lopencv_calib3d -o "$tmp/ref"
"$tmp/ref" > "$here/footprint_ref.json"
echo "wrote $here/footprint_ref.json"
