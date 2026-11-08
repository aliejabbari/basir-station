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
