#!/usr/bin/env bash
# Rebuilds the two fake Jetson roots and the probe outputs the Rust tests and demo mode read.
#   regen.sh <dir holding fixture_vns_root>   (the BASIR files extracted from the vns copy of 2026-10-17)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
NV=${1:-/home/jabbari/nv2/basir_build}
FXV=$NV/fixture_vns_root
FXT=$NV/fixture_troubled_root
[ -d "$FXV/home/vns/Desktop/moj/Basir_HIL_06314e5" ] || { echo "no extracted BASIR tree in $FXV"; exit 1; }
if [ ! -d "$FXT" ]; then cp -a "$FXV" "$FXT"; fi
python3 "$here/make_fake_root.py" "$FXV" --variant vns
python3 "$here/make_fake_root.py" "$FXT" --variant troubled
B=/home/vns/Desktop/moj/Basir_HIL_06314e5
SEC=identity,health,services,processes,runtime,devices,builds,data,runs
for v in vns troubled; do
  R=$NV/fixture_${v}_root
  python3 -I -B - --root "$R" --sections $SEC --deep --config $B/config/serial_hil_imx_flight.cfg \
    --analyze-run /home/vns/Desktop/Important_temp/run_outputs/run_20260907_101912_161 \
    --analyze-run /home/vns/Desktop/Important_temp/run_outputs/run_20260907_123456_170 \
    --analyze-run /home/vns/Camera_logger/15_2023-11-21_20-57-20 \
    --analyze-run /home/vns/Camera_logger/16_2023-11-21_22-10-00 \
    --coverage /home/vns/Desktop/Important_temp/run_outputs/run_20260907_123456_170 \
    --tiles-root /home/vns/Desktop/moj/data/map/Sattlite/merged_all --dem-path /home/vns/Desktop/moj/data/map/DEM/esfahan.tif \
    --log $B/run_outputs/service_logs/basir_service.log < "$here/../probe/basir_probe.py" > "$here/probe_${v}_full.json"
  python3 -I -B - --root "$R" < "$here/../probe/basir_probe.py" > "$here/probe_${v}_quick.json"
done
ls -la "$here"/probe_*.json
