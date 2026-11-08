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
