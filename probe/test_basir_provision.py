#!/usr/bin/env python3
"""Tests of basir_provision.py on the dev PC (no board): package fields and Depends, git blob ids, building a
commit next to the running build with a stand-in cmake (real make), switching the Basir_HIL link with the
service logs made first, what a restore leaves behind, folders not the user's.
  python3 -m pytest -q probe/test_basir_provision.py"""
import base64, json, os, shutil, stat, subprocess, sys, tempfile, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "basir_provision.py")
sys.path.insert(0, HERE)
import basir_provision as bp  # noqa: E402

FAKE_CMAKE = r'''#!/usr/bin/env python3
import os, sys
a = sys.argv[1:]
src = a[a.index("-S") + 1]; bdir = a[a.index("-B") + 1]
defs = [x[2:] for x in a if x.startswith("-D")]
os.makedirs(os.path.join(bdir, "CMakeFiles", "basir_lib.dir"), exist_ok=True)
with open(os.path.join(bdir, "CMakeCache.txt"), "w") as f:
    f.write("# fake\n")
    for d in defs:
        k, v = d.split("=", 1)
        if os.environ.get("FAKE_DROP") and k.split(":")[0] == os.environ["FAKE_DROP"]:
            v = "OFF"
        f.write(("%s=%s\n" % (k, v)) if ":" in k else ("%s:STRING=%s\n" % (k, v)))
gdal = "" if os.environ.get("FAKE_NO_GDAL") else " -DBASIR_HAS_GDAL=1"
with open(os.path.join(bdir, "CMakeFiles", "basir_lib.dir", "flags.make"), "w") as f:
    f.write("CXX_DEFINES = -DBASIR_HAS_DEM=1%s\n" % gdal)
with open(os.path.join(bdir, "Makefile"), "w") as f:
    f.write("all:\n\t@echo '[ 40%] Building CXX object src/a.cpp.o'\n\t@echo '[100%] Linking CXX executable basir'\n"
            "\t@printf '#!/bin/sh\\necho basir\\n' > basir && chmod +x basir\n"
            "\t@printf '#!/bin/sh\\n[ \"$$1\" = --selftest ] && echo selftest ok\\n' > basir_poori_tool && chmod +x basir_poori_tool\n")
print("-- Configuring done (%s)" % os.path.basename(src))
'''


def put(path, text, mode=None):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)
    if mode:
        os.chmod(path, mode)


class Fields(unittest.TestCase):
    def test_depends(self):
        g = bp.parse_depends("nvidia-l4t-core (>> 36.4-0), nvidia-l4t-core (<< 36.5-0), libgstreamer1.0-0 | libgst-x, libc6:arm64 (>= 2.34)")
        self.assertEqual(g[0], [("nvidia-l4t-core", ">>", "36.4-0")])
        self.assertEqual(g[2], [("libgstreamer1.0-0", None, None), ("libgst-x", None, None)])
        self.assertEqual(g[3], [("libc6", ">=", "2.34")])
        self.assertEqual(bp.parse_depends(""), [])

    def test_fields(self):
        f = bp.parse_fields("Package: nvidia-l4t-gstreamer\nVersion: 36.4.3-20250107174145\nDepends: a,\n b (>= 1)\nArchitecture: arm64\n")
        self.assertEqual(f["Package"], "nvidia-l4t-gstreamer")
        self.assertEqual(f["Depends"], "a, b (>= 1)")

    def test_l4t(self):
        self.assertEqual(bp.parse_l4t("# R36 (release), REVISION: 4.3, GCID: 38968081, BOARD: generic, EABI: aarch64"), "36.4.3")
        self.assertIsNone(bp.parse_l4t("garbage"))

    @unittest.skipUnless(shutil.which("git"), "git")
    def test_blob_ids_are_gits(self):
        d = tempfile.mkdtemp()
        try:
            put(os.path.join(d, "a.cfg"), "[map]\nx = 1\n")
            os.symlink("a.cfg", os.path.join(d, "l"))
            want = subprocess.check_output(["git", "hash-object", os.path.join(d, "a.cfg")]).decode().strip()
            r = bp.blobs(d, ["a.cfg", "l", "missing", "../etc/passwd"])["blobs"]
            self.assertEqual(r["a.cfg"], want)
            link = subprocess.run(["git", "hash-object", "--stdin"], input=b"a.cfg", stdout=subprocess.PIPE).stdout.decode().strip()
            self.assertEqual(r["l"], link)
            self.assertIsNone(r["missing"])
            self.assertIsNone(r["../etc/passwd"])
            t = bp.texts(d, ["a.cfg"])["files"]["a.cfg"]
            self.assertEqual(base64.b64decode(t["b64"]).decode(), "[map]\nx = 1\n")
        finally:
            shutil.rmtree(d)

    def test_cmakecache(self):
        d = tempfile.mkdtemp()
        try:
            put(os.path.join(d, "CMakeCache.txt"), "// c\nOpenCV_DIR:PATH=/x/lib/cmake/opencv4\nBASIR_ENABLE_REDI:BOOL=ON\n#x\nCMAKE_CUDA_ARCHITECTURES:STRING=87\n")
            r = bp.cmakecache(os.path.join(d, "CMakeCache.txt"))
            self.assertEqual(r["kv"]["OpenCV_DIR"], "/x/lib/cmake/opencv4")
            self.assertEqual(r["types"]["BASIR_ENABLE_REDI"], "BOOL")
            self.assertFalse(bp.cmakecache(os.path.join(d, "nope"))["ok"])
        finally:
            shutil.rmtree(d)


class Build(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.moj = os.path.join(self.tmp, "Desktop", "moj")
        old = os.path.join(self.moj, "Basir_HIL_06314e5")
        put(os.path.join(old, "CMakeLists.txt"), "old\n")
        put(os.path.join(old, "run_basir_hil.sh"), '#!/bin/bash\nCONFIG="%s/config/serial_hil_python_like.cfg"\nexec x\n' % old, 0o755)
        put(os.path.join(old, "config", "serial_hil_python_like.cfg"), "[streamer]\nport = /dev/ttyTHS1\n")
        put(os.path.join(old, "config", "serial_hil_imx_flight.cfg"), "[map]\nlens_cx = 745\n")
        put(os.path.join(old, "models", "big.onnx"), "weights")
        put(os.path.join(old, "build", "basir"), "old binary", 0o755)
        put(os.path.join(old, "run_outputs", "service_logs", "basir_service.log"), "old log")
        os.symlink("Basir_HIL_06314e5", os.path.join(self.moj, "Basir_HIL"))
        # the commit's tree, as git archive makes it
        src = os.path.join(self.tmp, "src", "Basir_HIL_4b72589")
        put(os.path.join(src, "CMakeLists.txt"), "generic\n")
        put(os.path.join(src, "deploy", "CMakeLists.jetson.txt"), "jetson\n")
        put(os.path.join(src, "run_basir_hil.sh"), "#!/bin/bash\nexec git\n", 0o755)
        put(os.path.join(src, "config", "serial_hil_python_like.cfg"), "[streamer]\nport = /dev/ttyTHS0\n")
        put(os.path.join(src, "config", "serial_hil_imx_flight.cfg"), "[map]\nlens_cx = 700\n[poori]\nenabled = false\n")
        self.archive = os.path.join(self.tmp, "Basir_HIL_4b72589.tar.gz")
        subprocess.check_call(["tar", "-czf", self.archive, "-C", os.path.join(self.tmp, "src"), "Basir_HIL_4b72589"])
        self.cmake = os.path.join(self.tmp, "tools", "cmake-3.28.6-linux-aarch64", "bin", "cmake")
        put(self.cmake, FAKE_CMAKE, 0o755)
        self.old, self.new = old, os.path.join(self.moj, "Basir_HIL_4b72589")

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def spec(self, **kw):
        merged = "[map]\nlens_cx = 745\n\n[poori]\nenabled = false\n"
        s = {
            "new_dir": self.new, "old_dir": self.old, "source": self.archive, "stamp": "1700000000",
            "commit": {"commit": "4b72589" + "0" * 33, "short": "4b72589", "date": "2026-11-07", "subject": "x"},
            "carry": [{"rel": "config/serial_hil_python_like.cfg"}, {"rel": "run_basir_hil.sh", "rewrite": [self.old + "/", self.new + "/"]}],
            "merge": [{"rel": "config/serial_hil_imx_flight.cfg", "board_md5": bp.md5_file(os.path.join(self.old, "config", "serial_hil_imx_flight.cfg")),
                       "content_b64": base64.b64encode(merged.encode()).decode(), "sections": ["poori"]}],
            "cmake": self.cmake, "cmake_args": ["-DCMAKE_BUILD_TYPE:STRING=Release", "-DBASIR_ENABLE_REDI:BOOL=ON", "-DCMAKE_CUDA_ARCHITECTURES=87"],
            "expect_cache": {"CMAKE_BUILD_TYPE": "Release", "BASIR_ENABLE_REDI": "ON", "CMAKE_CUDA_ARCHITECTURES": "87"},
            "jobs": 2, "selftests": [{"binary": "basir_poori_tool", "args": ["--selftest"]}],
            "status": os.path.join(self.tmp, "status.json"), "first_step": 4, "total": 13,
        }
        s.update(kw)
        p = os.path.join(self.tmp, "spec.json")
        with open(p, "w") as f:
            json.dump(s, f)
        return p

    def run_build(self, env=None, before=None, **kw):
        e = dict(os.environ)
        e.update(env or {})
        spec = self.spec(**kw)
        if before:
            before()
        p = subprocess.run([sys.executable, SCRIPT, "build", spec], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=e)
        with open(os.path.join(self.tmp, "status.json")) as f:
            return p.returncode, p.stdout.decode(), json.load(f)

    def test_build_like_by_hand(self):
        rc, log, st = self.run_build()
        self.assertEqual(rc, 0, log)
        self.assertTrue(st["ok"], st)
        self.assertIn("== step 4/13: prepare", log)
        self.assertIn("[100%] Linking CXX executable basir", log)
        self.assertIn("== built", log)
        n = self.new
        self.assertEqual(open(os.path.join(n, "CMakeLists.txt")).read(), "jetson\n")
        self.assertTrue(open(os.path.join(n, "DEPLOYED_COMMIT")).read().startswith("4b72589"))
        # the old build's files that git does not know came along, its outputs did not
        self.assertEqual(open(os.path.join(n, "models", "big.onnx")).read(), "weights")
        self.assertFalse(os.path.exists(os.path.join(n, "run_outputs")))
        self.assertNotEqual(open(os.path.join(n, "build", "basir")).read(), "old binary")
        # carried back, the run script's CONFIG= moved to the new build
        self.assertEqual(open(os.path.join(n, "config", "serial_hil_python_like.cfg")).read(), "[streamer]\nport = /dev/ttyTHS1\n")
        rs = open(os.path.join(n, "run_basir_hil.sh")).read()
        self.assertIn('CONFIG="%s/config/serial_hil_python_like.cfg"' % n, rs)
        self.assertTrue(os.stat(os.path.join(n, "run_basir_hil.sh")).st_mode & stat.S_IXUSR)
        self.assertIn("[poori]", open(os.path.join(n, "config", "serial_hil_imx_flight.cfg")).read())
        self.assertIn("BASIR_HAS_GDAL", st["flags"])
        self.assertEqual(st["selftests"], [{"binary": "basir_poori_tool", "ok": True, "exit": 0}])
        # the old build is untouched
        self.assertEqual(open(os.path.join(self.old, "build", "basir")).read(), "old binary")
        # a second build keeps the first one aside, never deletes it
        rc, log, st = self.run_build()
        self.assertEqual(rc, 0, log)
        self.assertTrue(os.path.isdir(self.new + ".prev_1700000000"))

    def test_refuses_without_gdal(self):
        rc, log, st = self.run_build(env={"FAKE_NO_GDAL": "1"})
        self.assertNotEqual(rc, 0)
        self.assertIn("BASIR_HAS_GDAL", st["error"])
        self.assertIn("== failed at step 8/13", log)

    def test_refuses_a_lost_feature(self):
        rc, log, st = self.run_build(env={"FAKE_DROP": "BASIR_ENABLE_REDI"})
        self.assertNotEqual(rc, 0)
        self.assertEqual(st["cache_diff"], [{"key": "BASIR_ENABLE_REDI", "old": "ON", "new": "OFF"}])

    def test_refuses_a_board_file_changed_since_the_plan(self):
        rc, log, st = self.run_build(before=lambda: put(os.path.join(self.old, "config", "serial_hil_imx_flight.cfg"), "[map]\nlens_cx = 1\n"))
        self.assertNotEqual(rc, 0)
        self.assertIn("changed on the board", st["error"])

    def test_never_replaces_the_running_build(self):
        rc, log, st = self.run_build(new_dir=self.old)
        self.assertNotEqual(rc, 0)
        self.assertIn("the service runs", st["error"])
        self.assertEqual(open(os.path.join(self.old, "build", "basir")).read(), "old binary")


class Switch(unittest.TestCase):
    def test_switch_makes_logs_first(self):
        d = tempfile.mkdtemp()
        try:
            for b in ("Basir_HIL_a", "Basir_HIL_b"):
                put(os.path.join(d, b, "build", "basir"), "x", 0o755)
            os.symlink("Basir_HIL_a", os.path.join(d, "Basir_HIL"))
            spec = {"moj": d, "target": "Basir_HIL_b", "logs": ["run_outputs/service_logs/basir_service.log", "run_outputs/service_logs/masih_bridge.log"], "note": "test"}
            r = bp.switch(spec)
            self.assertTrue(r["ok"], r)
            self.assertEqual(os.readlink(os.path.join(d, "Basir_HIL")), "Basir_HIL_b")
            self.assertEqual(sorted(r["made"]), sorted(spec["logs"]))
            self.assertTrue(os.path.isfile(os.path.join(d, "Basir_HIL_b", "run_outputs", "service_logs", "masih_bridge.log")))
            self.assertIn("Basir_HIL_a -> Basir_HIL_b (BASIR Station: test)", open(os.path.join(d, "basir_symlink_history.txt")).read())
            r = bp.switch(spec)
            self.assertEqual(r["made"], [])
            self.assertEqual(len(r["kept"]), 2)
            self.assertFalse(bp.switch({"moj": d, "target": "../x"})["ok"])
            self.assertFalse(bp.switch({"moj": d, "target": "Basir_HIL_c"})["ok"])
            os.unlink(os.path.join(d, "Basir_HIL"))
            os.makedirs(os.path.join(d, "Basir_HIL"))
            self.assertIn("real folder", bp.switch({"moj": d, "target": "Basir_HIL_a"})["error"])
        finally:
            shutil.rmtree(d)


class Leftovers(unittest.TestCase):
    def test_prev_folders_with_sizes(self):
        d = tempfile.mkdtemp()
        try:
            put(os.path.join(d, "Desktop", "moj", "Basir_HIL_x.prev_1700000000", "f"), "x" * 5000)
            put(os.path.join(d, "hil_bench.prev_1700000000", "g"), "y")
            put(os.path.join(d, "Desktop", "moj", "Basir_HIL_x", "f"), "keep")
            r = bp.leftovers(d)
            paths = [i["path"] for i in r["items"] if i["kind"] == "folder"]
            self.assertIn(os.path.join(d, "Desktop", "moj", "Basir_HIL_x.prev_1700000000"), paths)
            self.assertIn(os.path.join(d, "hil_bench.prev_1700000000"), paths)
            self.assertNotIn(os.path.join(d, "Desktop", "moj", "Basir_HIL_x"), paths)
            big = [i for i in r["items"] if i["path"].endswith("Basir_HIL_x.prev_1700000000")][0]
            self.assertGreaterEqual(big["bytes"], 4096)
            me = __import__("pwd").getpwuid(os.getuid()).pw_name
            self.assertEqual(bp.owners(me, [d])["not_owned"], [])
        finally:
            shutil.rmtree(d)


if __name__ == "__main__":
    unittest.main()
