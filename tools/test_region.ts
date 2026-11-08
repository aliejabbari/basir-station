// The page's tile arithmetic against the core's: every case of fixtures/areas/raster_cases.json
// (written by `cargo test -p station-core raster_fixture_for_the_page`) must give the same tiles.
// Run: npm run test:region
import cases from "../fixtures/areas/raster_cases.json";
import { colsAreaKm2, colsCount, coveredBy, regionCols, selectionRegion } from "../src/lib/region";
import type { AreaShape, Region, Runs } from "../src/lib/types";

let failed = 0;
const fail = (m: string) => {
  failed++;
  console.error("FAIL", m);
};

(cases as unknown as { region: Region; z: number; cols: Record<string, Runs> }[]).forEach((c, i) => {
  const got = regionCols(c.region, c.z)!;
  const want = new Map(Object.entries(c.cols).map(([k, v]) => [Number(k), v]));
  if (got.size !== want.size) return fail(`case ${i} (${c.region.kind}): ${got.size} columns, core has ${want.size}`);
  for (const [x, rs] of want) {
    const g = got.get(x);
    if (JSON.stringify(g) !== JSON.stringify(rs)) return fail(`case ${i} (${c.region.kind}) column ${x}: ${JSON.stringify(g)} vs ${JSON.stringify(rs)}`);
  }
});

// a 10 x 10 km box near Isfahan is about 100 km² (plus the tiles its edges cut), and a DEM over half of it covers half
const box: AreaShape = { kind: "rect", id: "a", name: "", bbox: [51.6, 32.6, 51.6 + 10 / (111.32 * Math.cos((32.645 * Math.PI) / 180)), 32.6 + 10 / 111.32] };
const cols = regionCols(selectionRegion([box])!, 18)!;
const km2 = colsAreaKm2(cols, 18);
if (km2 < 100 || km2 > 104) fail(`area ${km2} km²`);
const half = coveredBy(cols, 18, [51.0, 32.0, box.bbox[0] + (box.bbox[2] - box.bbox[0]) / 2, 34]);
if (Math.abs(half - 0.5) > 0.02) fail(`dem cover ${half}`);
if (coveredBy(cols, 18, [50, 31, 53, 35]) !== 1) fail("a DEM around everything covers it all");
if (colsCount(cols) < 5000) fail(`tiles ${colsCount(cols)}`);

if (failed) {
  console.error(`${failed} failed`);
  process.exit(1);
}
console.log(`region.ts: ${cases.length} core cases identical; area and DEM cover OK`);
