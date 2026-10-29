#!/usr/bin/env python3
"""Tests of basir_camera.py against its fake camera (a known pinhole + distortion camera rendering the 5x7
board through a scripted run of poses), on the dev PC: no board, no network.

  1. the numpy focus filters equal OpenCV's (so a board without cv2 shows the same numbers);
  2. end to end: ready line, /state, /preview.jpg, /crop.jpg, calibration mode with auto capture until 31
     views (30 kept), /undo, /solve, /result against the fake camera's truth; stdin EOF stops it within 2 s;
  3. cv2 that cannot be imported (a broken cv2 package first on --pydir): focus mode still serves, opencv false,
     calibration refused; SIGTERM stops it.
  python3 test_basir_camera.py [-v]     (~1-2 min; BASIR_CAMERA_TEST_TMP=DIR keeps the sessions there)"""
import importlib.util, json, os, select, shutil, signal, subprocess, sys, tempfile, time, unittest
import urllib.error, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "basir_camera.py")
TMP = os.environ.get("BASIR_CAMERA_TEST_TMP") or tempfile.mkdtemp(prefix="basir_camera_test_")


class Server:
    def __init__(self, name, *args):
        self.log = os.path.join(TMP, name + ".log")
        self.errf = open(self.log, "w")
        self.p = subprocess.Popen([sys.executable, SCRIPT, "--port", "0", *args], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=self.errf)
        r, _, _ = select.select([self.p.stdout], [], [], 40)
        line = self.p.stdout.readline() if r else b""
        if not line:
            self.kill()
            raise AssertionError("no ready line; log:\n" + open(self.log).read())
        self.ready = json.loads(line)
        self.base = "http://127.0.0.1:%d" % self.ready.get("port", 0)

    def get(self, path):
        try:
            with urllib.request.urlopen(self.base + path, timeout=10) as r:
                return r.status, dict(r.headers), r.read()
        except urllib.error.HTTPError as e:
            return e.code, dict(e.headers), e.read()

    def state(self):
        return json.loads(self.get("/state")[2])

    def post(self, path, body=None):
        req = urllib.request.Request(self.base + path, data=json.dumps(body or {}).encode(), method="POST",
                                     headers={"Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=10) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read())

    def wait_exit(self, timeout):
        t0 = time.time()
        try:
            self.p.wait(timeout)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
            return None
        return time.time() - t0

    def kill(self):
        if self.p.poll() is None:
            self.p.kill()
            self.p.wait()
        for f in (self.p.stdin, self.p.stdout, self.errf):
            try:
                f.close()
            except (OSError, ValueError):
                pass


def poll(fn, timeout, step=0.3):
    t_end = time.time() + timeout
    while time.time() < t_end:
        v = fn()
        if v:
            return v
        time.sleep(step)
    return fn()


class TestFilters(unittest.TestCase):
    def test_numpy_focus_equals_cv2(self):
        spec = importlib.util.spec_from_file_location("bc", SCRIPT)
        bc = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(bc)
        bc.load_libs()
        import numpy as np
        import cv2
        rng = np.random.default_rng(0)
        img = cv2.GaussianBlur(rng.integers(0, 256, (320, 320)).astype(np.uint8), (0, 0), 2.0)
        with_cv = bc.sharpness(img)
        bc.cv2 = None
        without = bc.sharpness(img)
        self.assertAlmostEqual(with_cv, without, delta=1e-4 * with_cv)
        png = bc.png_gray(img)
        self.assertTrue(np.array_equal(cv2.imdecode(np.frombuffer(png, np.uint8), cv2.IMREAD_UNCHANGED), img))
        self.assertEqual(bc.resize(img, 100, 75).shape, (75, 100))


class TestFake(unittest.TestCase):
    def test_calibration_end_to_end(self):
        root = os.path.join(TMP, "sessions")
        s = Server("fake", "--fake", "--fake-hold", "1.0", "--session-root", root)
        try:
            self.assertTrue(s.ready["ready"], s.ready)
            self.assertTrue(s.ready["opencv"])
            self.assertEqual(s.ready["size"], [1456, 1088])
            time.sleep(1.0)
            st = s.state()
            for k in ("seq", "fps", "size", "opencv", "mode", "error", "focus", "detect", "views", "coverage", "tips",
                      "brightness", "solve", "session"):
                self.assertIn(k, st)
            self.assertEqual(st["mode"], "focus")
            self.assertEqual([r["name"] for r in st["focus"]["regions"]], ["centre", "tl", "tr", "bl", "br"])
            self.assertTrue(all(r["score"] > 0 and r["peak"] >= r["score"] for r in st["focus"]["regions"]))
            self.assertGreater(st["fps"], 5)
            code, h, body = s.get("/preview.jpg?w=960&q=80")
            self.assertEqual((code, h["Content-Type"], body[:2]), (200, "image/jpeg", b"\xff\xd8"))
            import numpy as np
            import cv2
            self.assertEqual(cv2.imdecode(np.frombuffer(body, np.uint8), 0).shape, (717, 960))
            code, h, body = s.get("/crop.jpg?x=5&y=1080&size=400")
            self.assertEqual(cv2.imdecode(np.frombuffer(body, np.uint8), 0).shape, (400, 400))
            self.assertEqual(h["X-Crop"], "0,688,400,400")
            self.assertEqual(s.get("/result")[0], 404)
            self.assertEqual(s.post("/capture")[1]["reason"], "not_calib_mode")

            self.assertEqual(s.post("/mode", {"mode": "calib"}), (200, {"ok": True}))
            self.assertEqual(s.post("/auto", {"on": True})[0], 200)
            t0 = time.time()
            st = poll(lambda: (lambda x: x if x["views"]["count"] >= 31 else None)(s.state()), 100, 1.0)
            self.assertIsNotNone(st, "fewer than 31 views")
            print("\n  31 views in %.0f s; detect %.1f ms, focus %.1f ms per frame; tips %s"
                  % (time.time() - t0, st["timing"]["detect_ms"], st["timing"]["focus_ms"], st["tips"]), flush=True)
            self.assertEqual(len(st["coverage"]["grid"]), 3)
            self.assertEqual(len(st["coverage"]["grid"][0]), 4)
            self.assertEqual(s.post("/auto", {"on": False})[0], 200)
            time.sleep(1.5)                            # let a capture in flight land
            n = s.state()["views"]["count"]
            code, r = s.post("/undo")
            self.assertTrue(r["ok"])
            self.assertEqual(s.state()["views"]["count"], n - 1)
            views = os.path.join(st["session"], "views")
            self.assertFalse(os.path.exists(os.path.join(views, r["deleted"] + ".png")))
            self.assertEqual(len([f for f in os.listdir(views) if f.endswith(".png")]), n - 1)
            with open(os.path.join(views, sorted(f for f in os.listdir(views) if f.endswith(".json"))[0])) as f:
                j = json.load(f)
            self.assertEqual(len(j["corners_subpix"]), 35)

            self.assertEqual(s.post("/solve")[0], 200)
            done = poll(lambda: (lambda x: x if x["solve"]["state"] in ("done", "failed") else None)(s.state()), 120, 0.5)
            self.assertEqual(done["solve"]["state"], "done", done["solve"])
            code, h, body = s.get("/result")
            self.assertEqual(code, 200)
            res = json.loads(body)
            c, K, D = res["chosen"], st["fake"]["K"], st["fake"]["D"]
            print("  solved (%s, %d views): fx %.2f fy %.2f cx %.2f cy %.2f rms %.3f | truth %.2f %.2f %.2f %.2f"
                  " | halves sigma %s" % (res["used"], len(res["views_used"]), c["fx"], c["fy"], c["cx"], c["cy"],
                                          c["rms"], K[0][0], K[1][1], K[0][2], K[1][2],
                                          {k: round(v, 2) for k, v in res["halves_sigma"].items()}), flush=True)
            for k, t in (("fx", K[0][0]), ("fy", K[1][1]), ("cx", K[0][2]), ("cy", K[1][2])):
                self.assertLess(abs(c[k] - t), 1.5, k)     # 0.16 % of f; this fake gives ~0.3 / 0.8 px
            self.assertLess(c["rms"], 0.2)
            for k1, k2 in zip(c["dist"][:2], D[:2]):
                self.assertLess(abs(k1 - k2), 0.02)
            for k in ("chosen", "used", "plain", "ro", "flatness_mm", "halves_sigma", "views_used", "per_view_rms",
                      "image_size", "board", "created"):
                self.assertIn(k, res)
            self.assertEqual(res["board"], {"cols": 5, "rows": 7, "square_mm": 28.5})
            self.assertEqual(len(res["per_view_rms"]), len(res["views_used"]))
            self.assertEqual(len(c["dist"]), 5)
            self.assertTrue(os.path.exists(os.path.join(st["session"], "calib_result.json")))

            code, r = s.post("/reset")
            self.assertNotEqual(r["session"], st["session"])
            self.assertEqual(s.state()["views"]["count"], 0)

            s.p.stdin.close()                          # the SSH channel closes
            dt = s.wait_exit(5)
            self.assertIsNotNone(dt, "still running 5 s after stdin EOF")
            self.assertLess(dt, 2.0)
            self.assertEqual(s.p.returncode, 0)
            print("  exit %.2f s after stdin EOF" % dt, flush=True)
        finally:
            s.kill()


class TestNoOpenCV(unittest.TestCase):
    def test_focus_without_cv2(self):
        pyd = os.path.join(TMP, "pydir_broken", "cv2")
        os.makedirs(pyd, exist_ok=True)
        with open(os.path.join(pyd, "__init__.py"), "w") as f:
            f.write("raise ImportError('libopencv: not on this board')\n")
        s = Server("nocv", "--fake", "--pydir", os.path.dirname(pyd), "--session-root", os.path.join(TMP, "s2"))
        try:
            self.assertTrue(s.ready["ready"], s.ready)
            self.assertFalse(s.ready["opencv"])
            time.sleep(2.0)
            st = s.state()
            self.assertFalse(st["opencv"])
            self.assertIn("not on this board", st["opencv_error"])
            self.assertTrue(all(r["score"] > 0 for r in st["focus"]["regions"]))
            self.assertGreater(st["seq"], 2)
            code, h, body = s.get("/preview.jpg?w=480")
            self.assertEqual(code, 200)
            self.assertTrue(h["Content-Type"].startswith("image/"))
            self.assertEqual(s.get("/crop.jpg?x=700&y=500&size=200")[0], 200)
            s.post("/mode", {"mode": "calib"})
            time.sleep(0.5)
            self.assertIn("opencv_missing", s.state()["tips"])
            self.assertEqual(s.post("/solve")[1]["reason"], "no_opencv")
            self.assertEqual(s.post("/capture")[1]["reason"], "no_opencv")
            print("\n  without cv2: %.1f fps, focus %.1f ms per frame, preview %s"
                  % (st["fps"], st["timing"]["focus_ms"], h["Content-Type"]), flush=True)
            s.p.send_signal(signal.SIGTERM)
            dt = s.wait_exit(5)
            self.assertIsNotNone(dt)
            self.assertLess(dt, 2.0)
        finally:
            s.kill()

    def test_flag_disables_cv2(self):
        s = Server("flag", "--fake", "--no-opencv", "--session-root", os.path.join(TMP, "s3"))
        try:
            self.assertFalse(s.ready["opencv"])
            self.assertEqual(s.state()["opencv_error"], "disabled")
            s.p.stdin.close()
            self.assertIsNotNone(s.wait_exit(5))
        finally:
            s.kill()


if __name__ == "__main__":
    try:
        unittest.main(verbosity=2)
    finally:
        if not os.environ.get("BASIR_CAMERA_TEST_TMP"):
            shutil.rmtree(TMP, ignore_errors=True)
