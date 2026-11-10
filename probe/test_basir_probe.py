#!/usr/bin/env python3
"""Tests of basir_probe.py's binary scan on the dev PC: the config keys a BASIR binary reads are its
"section.key" string literals, so every section BASIR has must be known to the scan, or a build that reads
the keys is reported as ignoring them (a Poori build showed its six [poori] keys as ignored).
  python3 -m pytest -q probe/test_basir_probe.py"""
import os, sys, tempfile, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import basir_probe as bp  # noqa: E402

POORI = ["poori.baud_rate", "poori.enabled", "poori.port", "poori.rx_crc16", "poori.tx_crc16", "poori.tx_rate_hz"]


class ScanBinary(unittest.TestCase):
    def scan(self, literals):
        with tempfile.NamedTemporaryFile(delete=False) as f:
            f.write(b"\x7fELF\x00" + b"".join(l.encode() + b"\x00" for l in literals))
        try:
            return bp.scan_binary(f.name, [])
        finally:
            os.unlink(f.name)

    def test_poori_keys_are_read(self):
        keys = self.scan(POORI + ["map.dem_path", "masih.enabled"])["cfg_keys"]
        for k in POORI + ["map.dem_path", "masih.enabled"]:
            self.assertIn(k, keys)

    def test_other_dotted_strings_are_not_keys(self):
        keys = self.scan(["basir.log", "libgdal.so", "frames_log.tsv", "poori.enabled"])["cfg_keys"]
        self.assertEqual(keys, ["poori.enabled"])

    def test_every_flight_config_section_is_known(self):
        # the sections of BASIR's flight config (the [poori] one came with the Poori builds)
        for sec in ("data", "map", "processing", "streamer", "hil_serial", "matcher", "classical", "ground_speed",
                    "masih", "hil_camera_serial", "ui_serial", "poori"):
            self.assertIn(sec, bp.KEY_SECTIONS)


if __name__ == "__main__":
    unittest.main()


class LiveCameraConfig(unittest.TestCase):
    """With the live camera on, BASIR never reads [data]: its recording is not a required input."""

    def test_data_paths_are_unused_with_the_live_camera(self):
        kv = {"hil_camera_serial.enabled": "true", "data.file": "/nowhere/Kashan_2/timestamps.txt",
              "data.images_dir": "/nowhere/Kashan_2", "map.dem_path": "/nowhere/dem.tif"}
        kinds = {p["key"]: p["kind"] for p in bp.cfg_paths(kv, "/")}
        self.assertEqual(kinds["data.file"], "unused")
        self.assertEqual(kinds["data.images_dir"], "unused")
        self.assertEqual(kinds["map.dem_path"], "input", "the map is read either way")
        # replaying the recording (live camera off): the recording is required
        kv["hil_camera_serial.enabled"] = "false"
        self.assertEqual({p["key"]: p["kind"] for p in bp.cfg_paths(kv, "/")}["data.file"], "input")


class LinkStatus(unittest.TestCase):
    """The autopilot's packet counter and protocol, from BASIR's own status lines."""

    def test_poori_with_the_live_camera(self):
        log = ("[INFO] Poori HIL: /dev/ttyTHS1 @ 115200\n"
               "[INFO] Poori+Camera HIL staged idle: pkts=120 bytes=7440 sync=0 dec=120 attempts=0 drop=0 ring_drop=0 "
               "job_drop=0 last_size=0 len=0 crc_fail=3 camera_seq=10 camera_age=4.0ms camera_err=\n"
               "[INFO] Poori+Camera HIL staged idle: pkts=250 bytes=15500 sync=0 dec=250 attempts=0 drop=0 ring_drop=0 "
               "job_drop=0 last_size=0 len=0 crc_fail=4 camera_seq=20 camera_age=4.0ms camera_err=\n")
        self.assertEqual(bp.link_status(log), {"mohajer_pkts": 250, "mohajer_bytes": 15500, "link": "poori", "crc_fail": 4})

    def test_mohajer_both_ways(self):
        cam = "[INFO] Serial+Camera HIL staged idle: pkts=9 bytes=648 sync=9 dec=9 attempts=9 drop=0 crc_fail=0 camera_seq=1\n"
        self.assertEqual(bp.link_status(cam)["link"], "mohajer")
        self.assertEqual(bp.link_status(cam)["mohajer_pkts"], 9)
        idle = "[INFO] Serial HIL: idle… MOHAJER pkts=54321 bytes=868000 (send telemetry to see traffic)\n"
        self.assertEqual(bp.link_status(idle), {"mohajer_pkts": 54321, "mohajer_bytes": 868000, "link": "mohajer", "crc_fail": None})

    def test_no_status_line_yet(self):
        self.assertEqual(bp.link_status("[INFO] Poori HIL: /dev/ttyTHS1 @ 115200\n")["link"], "poori")
        self.assertEqual(bp.link_status("[INFO] starting\n"), {"mohajer_pkts": None, "mohajer_bytes": None, "link": None, "crc_fail": None})


class TwoConfigs(unittest.TestCase):
    """What Station needs to keep a board at two configs: which config is which (by name or by Station's header),
    both read whole, the folders and backups in config/, the archive Station sets things aside in, whether the
    paths of a recording are on the board, and a frame table's track for the map coverage."""

    M = "/home/vns/Desktop/moj"

    def setUp(self):
        self.root = tempfile.mkdtemp()
        bp.ROOT, bp.DEADLINE = os.path.realpath(self.root), None

    def tearDown(self):
        bp.ROOT = ""
        import shutil
        shutil.rmtree(self.root, ignore_errors=True)

    def put(self, path, text=""):
        p = self.root + path
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as f:
            f.write(text)

    def test_roles_folders_and_archives(self):
        b = self.M + "/Basir_HIL_7948b22"
        self.put(b + "/run_basir_hil.sh", 'CONFIG="%s/config/serial_hil_imx_flight.cfg"\nexec ./build/basir "$CONFIG"\n' % b)
        self.put(b + "/config/serial_hil_imx_flight.cfg", "# TAKI_2026-10-18_HADI1\n[hil_camera_serial]\nenabled = true\n")
        self.put(b + "/config/serial_hil_dataset.cfg", "# by hand\n[hil_camera_serial]\nenabled = false\n[data]\nfile = /x/t.txt\n")
        self.put(b + "/config/replay.cfg", "# BASIR Station: serial HIL config, made from serial_hil_imx_flight.cfg.\n[a]\nb = 1\n")
        self.put(b + "/config/kashan_loma_nano.cfg", "[a]\nb = 2\n")
        self.put(b + "/config/serial_hil_imx_flight.cfg.orig", "old")
        self.put(b + "/config/.deleted_20261101-101010/old.cfg", "[a]\n")
        self.put(self.M + "/.config_archive/Basir_HIL_06314e5_20261108/kashan_rgb_full.cfg", "[a]\n")
        self.put(self.M + "/.config_archive/Basir_HIL_06314e5_20261108/x.cfg.20261021-162640.station.bak", "[a]\n")
        rep = bp.builds([])
        bd = [x for x in rep["builds"] if x["name"] == "Basir_HIL_7948b22"][0]
        by = {c["name"]: c for c in bd["configs"]}
        self.assertEqual(sorted(by), ["kashan_loma_nano.cfg", "replay.cfg", "serial_hil_dataset.cfg", "serial_hil_imx_flight.cfg"])
        # the two by name and the marked one are read whole; another config only summarised
        for n in ("serial_hil_imx_flight.cfg", "serial_hil_dataset.cfg", "replay.cfg"):
            self.assertIsNotNone(by[n].get("text"), n)
        self.assertNotIn("text", by["kashan_loma_nano.cfg"])
        self.assertEqual((by["replay.cfg"]["role"], by["replay.cfg"]["made_from"]), ("serial_hil", "serial_hil_imx_flight.cfg"))
        self.assertIsNone(by["serial_hil_dataset.cfg"]["role"], "the name alone makes it the serial HIL config")
        self.assertEqual(bd["config_backups"], ["serial_hil_imx_flight.cfg.orig"])
        self.assertEqual(bd["config_dirs"], [{"name": ".deleted_20261101-101010", "entries": 1}])
        a = rep["config_archives"]
        self.assertEqual([x["name"] for x in a], ["Basir_HIL_06314e5_20261108"])
        self.assertEqual(a[0]["path"], self.M + "/.config_archive/Basir_HIL_06314e5_20261108")
        self.assertEqual((a[0]["count"], a[0]["entries"][0]), (2, "kashan_rgb_full.cfg"))

    def test_stat_and_a_frame_table_track(self):
        rows = ["frame_index\tcamera_unix\tmatchbox_frame_counter\tfus_lat\tfus_lon\tfus_alt"]
        for i in range(50):
            # radians, as a logger session writes them
            rows.append("%d\t%.1f\t%d\t%.6f\t%.6f\t1650" % (i, 1049.0 + i * 0.1, 162646 + 10 * i, 0.5917 + i * 1e-6, 0.8997, ))
        self.put(self.M + "/data/poori_hil/timestamps_rebased.txt", "\n".join(rows) + "\n")
        self.put(self.M + "/data/Kashan_2/frame_000001.jpg", "j")
        s = {x["path"]: x for x in [bp.path_stat(p) for p in (self.M + "/data/poori_hil/timestamps_rebased.txt", self.M + "/data/Kashan_2", "/nowhere")]}
        self.assertEqual(s[self.M + "/data/Kashan_2"]["kind"], "dir")
        self.assertEqual(s[self.M + "/data/Kashan_2"]["entries"], 1)
        self.assertEqual(s[self.M + "/data/poori_hil/timestamps_rebased.txt"]["kind"], "file")
        self.assertFalse(s["/nowhere"]["exists"])
        a = bp.analyze_run(self.M + "/data/poori_hil/timestamps_rebased.txt", keep_track=100)
        self.assertEqual((a["kind"], a["rows"], a["nav"]), ("logger_session", 50, 50))
        self.assertAlmostEqual(a["lat_lo"], 33.90, places=1)
        c = bp.coverage(self.M + "/data/poori_hil/timestamps_rebased.txt", self.M + "/data/map/tiles", "")
        self.assertTrue(c["has_position"])
        self.assertEqual((c["points"] > 0, c["under"]), (True, 0), "no tiles there")
        self.assertIn("error", bp.analyze_run(self.M + "/data/Kashan_2/frame_000001.jpg"))

    def test_garbled_rows_do_not_spoil_a_track(self):
        # the Kashan logger table: radians, with a dozen rows the serial link garbled (1e34, 1e29, a column
        # shifted by one); before, the largest |lat| made the whole route read as degrees and no map was found
        rows = ["frame_index\tcamera_unix\tmatchbox_frame_counter\tfus_lat\tfus_lon\tfus_alt"]
        for i in range(200):
            rows.append("%d\t%.1f\t%d\t%.6f\t%.6f\t1650" % (i, 1049.0 + i * 0.1, 162646 + 10 * i, 0.5917 + i * 1e-6, 0.8997))
        rows[50] = "49\t1053.9\t163136\t1.835202e+29\t0.000052\t1650"
        rows[90] = "89\t1057.9\t163536\t0.900030\t1485.887939\t1650"
        rows[120] = "119\t1060.9\t163836\t-1.552816e+34\t-3.076167\t1650"
        rows[150] = "149\t1063.9\t164136\t0.900639\t0.591700\t1650"
        self.put(self.M + "/data/garbled/timestamps.txt", "\n".join(rows) + "\n")
        a = bp.analyze_run(self.M + "/data/garbled/timestamps.txt", keep_track=100)
        self.assertEqual((a["rows"], a["nav"]), (200, 196))
        self.assertAlmostEqual(a["lat_lo"], 33.90, places=1)
        self.assertAlmostEqual(a["lat_hi"], 33.91, places=1)
        self.assertAlmostEqual(a["lon_hi"], 51.55, places=1)
        self.assertTrue(all(33.8 < la < 34.0 and 51.5 < lo < 51.6 for la, lo in a["track"]))


class HilDatasets(unittest.TestCase):
    """BASIR Station HIL lists the datasets a serial-HIL config can replay: a frame table with its images, and
    the maps and DEMs under its track, all read on the board (fixtures/make_field_board.py)."""

    def setUp(self):
        sys.path.insert(0, os.path.join(HERE, "..", "fixtures"))
        import make_field_board
        self.fb = make_field_board
        self.root = tempfile.mkdtemp()
        make_field_board.build(self.root)
        bp.ROOT, bp.DEADLINE = os.path.realpath(self.root), None

    def tearDown(self):
        bp.ROOT = ""
        import shutil
        shutil.rmtree(self.root, ignore_errors=True)

    def report(self, only=None):
        b = bp.builds([])
        return bp.hil_datasets(b, bp.data(b), bp.list_runs(b, "/home/vns"), only)

    def test_every_dataset_with_its_map_and_dem(self):
        M = self.fb.M
        r = self.report()
        by = {d["file"]: d for d in r["datasets"]}
        kashan = by[M + "/data/Kashan_2/timestamps.txt"]
        self.assertEqual((kashan["kind"], kashan["name"], kashan["images_dir"]), ("config", "Kashan_2", M + "/data/Kashan_2"))
        self.assertEqual((kashan["rows"], kashan["images"], kashan["columns"], kashan["has_position"]), (60, 30, "logger", True))
        self.assertAlmostEqual(kashan["t1"] - kashan["t0"], 59 * 0.2, places=3)
        self.assertEqual(kashan["maps"][0]["path"], M + "/data/map/kashan")
        self.assertEqual(kashan["maps"][0]["hit"], kashan["maps"][0]["points"], "every point of the track has its tile")
        self.assertEqual([d["path"] for d in kashan["dems"]], [M + "/data/map/DEM/esfahan.tif"])
        self.assertEqual(kashan["dems"][0]["hit"], kashan["dems"][0]["points"])
        abyek = by[M + "/data/Abyek_1/timestamps.txt"]
        self.assertEqual(abyek["kind"], "data")
        self.assertEqual([m["path"] for m in abyek["maps"]], [M + "/data/map/Sattlite/merged_all"])
        self.assertEqual([d["path"] for d in abyek["dems"]], [M + "/data/map/DEM/tehran_abyek_dem.tif"])
        self.assertEqual(by[M + "/data/Varamin_3/timestamps.txt"]["dems"], [], "no DEM under Varamin")
        self.assertEqual(by[M + "/data/Hadi_1/timestamps.txt"]["maps"], [], "no map tile under Hadi")
        self.assertEqual(by[M + "/data/Empty_1/timestamps.txt"]["images"], 0)
        session = by[self.fb.LOGGER + "/timestamps.txt"]
        self.assertEqual((session["kind"], session["images"], session["serial_full_file"]), ("logger", 20, self.fb.LOGGER + "/serial_full.txt"))
        self.assertEqual(session["maps"][0]["path"], M + "/data/map/Sattlite/merged_all")
        # the maps and DEMs it found, the ones a config names marked
        self.assertEqual(sorted((m["root"], m["named"]) for m in r["maps"]), [(M + "/data/map/Sattlite/merged_all", False), (M + "/data/map/kashan", True)])
        self.assertEqual(sorted((d["path"], d["named"], d["box"] is not None) for d in r["dems"]), [
            (M + "/data/map/DEM/esfahan.tif", True, True), (M + "/data/map/DEM/hadi.tif", False, True), (M + "/data/map/DEM/tehran_abyek_dem.tif", False, True)])
        self.assertTrue(all("geo" not in d for d in r["dems"]))

    def test_a_dataset_behind_a_clean_link_is_listed_once(self):
        # vns-desktop: Qods1(varamin)/5_…, and the link Varamin_Qods1 to it that the station can write into a config
        M = self.fb.M
        real = bp.P(M + "/data/Qods1(varamin)")
        import shutil
        shutil.copytree(bp.P(M + "/data/Abyek_1"), real + "/5_2026-04-29_10-33-25")
        os.symlink("Qods1(varamin)/5_2026-04-29_10-33-25", bp.P(M + "/data/Varamin_Qods1"))
        files = [d["file"] for d in self.report()["datasets"]]
        self.assertIn(M + "/data/Varamin_Qods1/timestamps.txt", files)
        self.assertNotIn(M + "/data/Qods1(varamin)/5_2026-04-29_10-33-25/timestamps.txt", files)
        self.assertIn(M + "/data/Abyek_1/timestamps.txt", files, "a copy is another dataset")

    def test_one_table_only_and_a_table_bp_cannot_replay(self):
        M = self.fb.M
        r = self.report({M + "/data/Abyek_1/timestamps.txt"})
        self.assertEqual([d["name"] for d in r["datasets"]], ["Abyek_1"])
        # a frame table without camera_unix is listed, said not to be one BASIR reads
        self.fb.put(self.root, M + "/data/Old_1/timestamps.txt", "a\tb\n1\t2\n")
        self.fb.put(self.root, M + "/data/Old_1/frame_000001.jpg", "j")
        old = [d for d in self.report()["datasets"] if d["name"] == "Old_1"][0]
        self.assertIsNone(old["columns"])
        self.assertFalse(old["has_position"])

    def test_the_whole_probe_answers(self):
        import json as _json
        import subprocess
        out = subprocess.run([sys.executable, "-I", "-B", os.path.join(HERE, "basir_probe.py"), "--root", self.root,
                              "--sections", "identity,services,builds,hil_datasets", "--budget-s", "60"],
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
        rep = _json.loads(out.stdout.decode("utf-8"))
        self.assertNotIn("hil_datasets", rep["errors"])
        self.assertGreaterEqual(len(rep["hil_datasets"]["datasets"]), 6)
        self.assertNotIn("data", rep, "only the sections asked for")
        self.assertNotIn("runs", rep)
