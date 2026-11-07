#!/usr/bin/env python3
"""Tests of basir_tiles_io.py, the board's end of a map copy, on the dev PC (no board, no network):

  1. the tile checks: good JPEG and PNG pass; truncated, empty, an HTML error page, 512x512, a broken PNG
     CRC fail, with a reason;
  2. the receiver: every good file arrives with its md5; a stream cut inside a file leaves no file under
     its final name and no .part; a bad tile and an md5 mismatch are refused; a good tile already there
     is kept, a truncated one is replaced; unsafe names are refused; SIGTERM and SIGKILL in the middle
     never leave a truncated tile under its final name;
  3. the sender: frames with md5, refusals, vanished files.
  python3 -m pytest -q probe/test_basir_tiles_io.py"""
import hashlib, io, os, signal, subprocess, sys, tarfile, tempfile, time, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "basir_tiles_io.py")
sys.path.insert(0, HERE)
import basir_tiles_io as tio  # noqa: E402


def jpeg(size=256, gray=False, seed=0):
    from PIL import Image
    im = Image.new("L" if gray else "RGB", (size, size))
    px = im.load()
    for y in range(0, size, 4):
        for x in range(0, size, 4):
            px[x, y] = (x * 7 + y * 3 + seed) % 256 if gray else ((x + seed) % 256, (y * 2) % 256, (x ^ y) % 256)
    b = io.BytesIO()
    im.save(b, "JPEG", quality=80)
    return b.getvalue()


def png(size=256):
    from PIL import Image
    im = Image.new("RGB", (size, size), (10, 120, 30))
    b = io.BytesIO()
    im.save(b, "PNG")
    return b.getvalue()


HTML = b"<!DOCTYPE html><html><head><title>404 Not Found</title></head><body>nope</body></html>"


def stream(files, end=True, md5s=None):
    """A tar stream as the station sends it: each file, then its .basir-md5, then .basir-end."""
    b = io.BytesIO()
    with tarfile.open(fileobj=b, mode="w|", format=tarfile.USTAR_FORMAT) as tf:
        for i, (name, data) in enumerate(files):
            for n, d in ((name, data), (tio.SIDECAR, ((md5s or {}).get(name) or hashlib.md5(data).hexdigest()).encode())):
                ti = tarfile.TarInfo(n)
                ti.size = len(d)
                tf.addfile(ti, io.BytesIO(d))
        if end:
            ti = tarfile.TarInfo(tio.END)
            ti.size = 0
            tf.addfile(ti, io.BytesIO(b""))
    return b.getvalue()


def receive(root, data, *opts):
    p = subprocess.run([sys.executable, SCRIPT, "--recv", root] + list(opts), input=data, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    lines = [l.split("\t") for l in p.stdout.decode().splitlines()]
    return p.returncode, lines


def walk(root):
    out = []
    for d, _, fs in os.walk(root):
        out += [os.path.relpath(os.path.join(d, f), root) for f in fs]
    return sorted(out)


class Checks(unittest.TestCase):
    def test_good_tiles(self):
        self.assertIsNone(tio.check_tile(jpeg()))
        self.assertIsNone(tio.check_tile(jpeg(gray=True)))
        self.assertIsNone(tio.check_tile(png()))
        self.assertIsNone(tio.check_tile(jpeg() + b"\0" * 300), "zero padding after EOI is fine")

    def test_bad_tiles(self):
        j = jpeg()
        self.assertEqual(tio.check_tile(b""), "empty")
        self.assertEqual(tio.check_tile(j[: len(j) // 2]), "truncated")
        self.assertEqual(tio.check_tile(j[:-1]), "truncated")
        self.assertEqual(tio.check_tile(j[:300]), "truncated")
        self.assertEqual(tio.check_tile(HTML), "html")
        self.assertEqual(tio.check_tile(b"   \n<html>"), "html")
        self.assertEqual(tio.check_tile(jpeg(512)), "size:512x512")
        self.assertEqual(tio.check_tile(png(512)), "size:512x512")
        p = png()
        self.assertEqual(tio.check_tile(p[:-12]), "truncated")
        broken = bytearray(p)
        broken[40] ^= 0xFF
        self.assertEqual(tio.check_tile(bytes(broken)), "png_crc")
        self.assertEqual(tio.check_tile(b"RIFF\0\0\0\0WEBPVP8 "), "webp")
        self.assertEqual(tio.check_tile(b"\x00\x01\x02garbage"), "not_an_image")
        self.assertEqual(tio.check_tile(j + b"junk"), "truncated")

    def test_names(self):
        self.assertEqual(tio.safe_rel("18/5/6.png", True), "18/5/6.png")
        self.assertEqual(tio.safe_rel("./18/5/6.png", True), "18/5/6.png")
        for n in ("../x.png", "/etc/passwd", "18/../../x.png", "18/5/6.txt", "18//6.png", ""):
            self.assertIsNone(tio.safe_rel(n, True), n)
        self.assertEqual(tio.safe_rel("esfahan.tif", False), "esfahan.tif")
        self.assertIsNone(tio.safe_rel("../esfahan.tif", False))

    def test_opencv_agrees(self):
        """What passes here decodes in OpenCV (BASIR's decoder); what fails does not, or is not 256x256."""
        try:
            import cv2, numpy as np
        except ImportError:
            self.skipTest("no cv2")
        j = jpeg()
        for data, good in ((j, True), (png(), True), (j[: len(j) // 3], False), (HTML, False), (b"", False)):
            self.assertEqual(tio.check_tile(data) is None, good)
            if data:
                img = cv2.imdecode(np.frombuffer(data, np.uint8), cv2.IMREAD_COLOR)
                if good:
                    self.assertEqual(img.shape, (256, 256, 3))
                elif data is HTML:
                    self.assertIsNone(img)


class Receive(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp(prefix="tiles_rx_")

    def test_good_stream(self):
        files = [("18/%d/%d.png" % (100 + i % 3, 7 + i), jpeg(seed=i)) for i in range(12)] + [("18/200/1.png", png())]
        rc, lines = receive(self.root, stream(files))
        self.assertEqual(rc, 0, lines)
        ok = {l[1]: l[2] for l in lines if l[0] == "ok"}
        self.assertEqual(len(ok), len(files))
        for name, data in files:
            self.assertEqual(ok[name], hashlib.md5(data).hexdigest())
            with open(os.path.join(self.root, name), "rb") as fh:
                self.assertEqual(fh.read(), data)
        self.assertEqual(lines[-1][0], "end")
        self.assertFalse([f for f in walk(self.root) if f.endswith(".part")])

    def test_cut_inside_a_file(self):
        files = [("18/1/%d.png" % i, jpeg(seed=i)) for i in range(5)]
        s = stream(files)
        cut = s.index(files[3][1]) + len(files[3][1]) // 2     # in the middle of the fourth tile
        rc, lines = receive(self.root, s[:cut])
        self.assertEqual(rc, 3)
        self.assertEqual(sorted(l[1] for l in lines if l[0] == "ok"), ["18/1/0.png", "18/1/1.png", "18/1/2.png"])
        self.assertEqual(walk(self.root), ["18/1/0.png", "18/1/1.png", "18/1/2.png"], "no partial file, no .part")

    def test_cut_before_its_md5(self):
        files = [("18/1/%d.png" % i, jpeg(seed=i)) for i in range(2)]
        s = stream(files)
        cut = s.index(files[1][1]) + len(files[1][1]) + 600     # the whole tile, not its checksum
        rc, lines = receive(self.root, s[:cut])
        self.assertEqual(rc, 3)
        self.assertEqual(walk(self.root), ["18/1/0.png"])
        self.assertIn(["bad", "18/1/1.png", "incomplete"], lines)

    def test_bad_and_mismatch_refused(self):
        j = jpeg()
        files = [("18/1/1.png", HTML), ("18/1/2.png", j[:400]), ("18/1/3.png", b""), ("18/1/4.png", jpeg(512)), ("18/1/5.png", j), ("18/1/6.png", j)]
        rc, lines = receive(self.root, stream(files, md5s={"18/1/6.png": "0" * 32}))
        self.assertEqual(rc, 0)
        bad = {l[1]: l[2] for l in lines if l[0] == "bad"}
        self.assertEqual(bad, {"18/1/1.png": "html", "18/1/2.png": "truncated", "18/1/3.png": "empty", "18/1/4.png": "size:512x512"})
        self.assertIn(["mismatch", "18/1/6.png", hashlib.md5(j).hexdigest(), "0" * 32], lines)
        self.assertEqual(walk(self.root), ["18/1/5.png"])

    def test_existing_tiles(self):
        good, new = jpeg(seed=1), jpeg(seed=2)
        os.makedirs(os.path.join(self.root, "18/1"))
        with open(os.path.join(self.root, "18/1/1.png"), "wb") as fh:
            fh.write(good)
        with open(os.path.join(self.root, "18/1/2.png"), "wb") as fh:
            fh.write(good[:500])                                  # truncated by an old copy
        rc, lines = receive(self.root, stream([("18/1/1.png", new), ("18/1/2.png", new)]))
        self.assertIn(["have", "18/1/1.png", hashlib.md5(good).hexdigest()], lines)
        self.assertIn(["ok", "18/1/2.png", hashlib.md5(new).hexdigest()], lines)
        with open(os.path.join(self.root, "18/1/1.png"), "rb") as fh:
            self.assertEqual(fh.read(), good, "a good tile is not overwritten")
        rc, lines = receive(self.root, stream([("18/1/1.png", new)]), "--overwrite")
        self.assertIn(["ok", "18/1/1.png", hashlib.md5(new).hexdigest()], lines)

    def test_unsafe_names(self):
        rc, lines = receive(self.root, stream([("../evil.png", jpeg()), ("18/1/x.sh", b"#!/bin/sh")]))
        self.assertEqual([l[0] for l in lines[:-1]], ["bad", "bad"])
        self.assertEqual(walk(self.root), [])
        self.assertFalse(os.path.exists(os.path.join(os.path.dirname(self.root), "evil.png")))

    def test_files_mode(self):
        tif = b"II*\0" + os.urandom(3000)
        rc, lines = receive(self.root, stream([("esfahan.tif", tif), ("bad.tif", b"<html>")]), "--files")
        self.assertIn(["ok", "esfahan.tif", hashlib.md5(tif).hexdigest()], lines)
        self.assertIn(["bad", "bad.tif", "not_a_tiff"], lines)

    def _killed(self, sig):
        files = [("18/1/%d.png" % i, jpeg(seed=i)) for i in range(3)]
        s = stream(files)
        cut = s.index(files[2][1]) + 1000
        p = subprocess.Popen([sys.executable, SCRIPT, "--recv", self.root, "--sync", "none"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        p.stdin.write(s[:cut])
        p.stdin.flush()
        time.sleep(0.6)
        p.send_signal(sig)
        out = p.communicate(timeout=10)[0].decode()
        names = walk(self.root)
        for n in names:
            if not n.endswith(".part"):
                with open(os.path.join(self.root, n), "rb") as fh:
                    self.assertIsNone(tio.check_tile(fh.read()), n)
        self.assertNotIn("18/1/2.png", names)
        return names, out

    def test_sigterm(self):
        names, out = self._killed(signal.SIGTERM)
        self.assertEqual(names, ["18/1/0.png", "18/1/1.png"], "the verified tiles are committed, the cut one is not")
        self.assertIn('"error":"stopped"', out)

    def test_sigkill(self):
        names, _ = self._killed(signal.SIGKILL)
        self.assertTrue(set(n for n in names if not n.endswith(".part")) <= {"18/1/0.png", "18/1/1.png"})


class CachedScan(unittest.TestCase):
    """basir_maps.cached_scan lists again only the columns whose folder changed, and gives exactly
    what a full scan gives (the receiver's renames change the column folder's mtime)."""

    def test_incremental_equals_full(self):
        import basir_maps as m
        home = tempfile.mkdtemp(prefix="scan_home_")
        old = os.environ.get("HOME")
        os.environ["HOME"] = home
        try:
            root = tempfile.mkdtemp(prefix="scan_tree_")
            for x in range(100, 130):
                os.makedirs(os.path.join(root, "18", str(x)))
                for y in range(7, 7 + x % 7):
                    with open(os.path.join(root, "18", str(x), "%d.png" % y), "wb") as fh:
                        fh.write(b"t" * (x + y))
            strip = lambda i: {k: v for k, v in i.items() if k not in ("cached", "rescanned", "free")}
            a = m.cached_scan(root)
            self.assertEqual(a["rescanned"], 30)
            b = m.cached_scan(root)
            self.assertEqual((b["rescanned"], b["cached"]), (0, True))
            self.assertEqual(strip(a), strip(b))
            rc, _ = receive(root, stream([("18/105/99.png", jpeg()), ("18/140/1.png", jpeg())]))
            self.assertEqual(rc, 0)
            c = m.cached_scan(root)
            self.assertEqual(c["rescanned"], 2, "only the two columns the copy wrote to")
            self.assertEqual(strip(c), strip(m.scan(root)))
        finally:
            if old is not None:
                os.environ["HOME"] = old


class Send(unittest.TestCase):
    def test_frames(self):
        root = tempfile.mkdtemp(prefix="tiles_tx_")
        os.makedirs(os.path.join(root, "18/1"))
        j = jpeg()
        for n, d in (("1", j), ("2", HTML), ("3", j[:100])):
            with open(os.path.join(root, "18/1/%s.png" % n), "wb") as fh:
                fh.write(d)
        names = "18/1/1.png\n18/1/2.png\n18/1/3.png\n18/1/4.png\n"
        p = subprocess.run([sys.executable, SCRIPT, "--send", root], input=names.encode(), stdout=subprocess.PIPE)
        out = p.stdout
        head = ("F\t%d\t18/1/1.png\n" % len(j)).encode()
        self.assertTrue(out.startswith(head + j + b"M\t" + hashlib.md5(j).hexdigest().encode() + b"\n"))
        rest = out[len(head) + len(j) + 35:].decode().splitlines()
        self.assertEqual(rest[:3], ["R\t18/1/2.png\thtml", "R\t18/1/3.png\ttruncated", "V\t18/1/4.png"])
        self.assertTrue(rest[3].startswith("E\t"))


if __name__ == "__main__":
    unittest.main()
