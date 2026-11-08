#!/usr/bin/env python3
"""Tests of the station's two removal operations in basir_actions.py and of the probe's folder sizes, on the
dev PC (no board): a config is moved into a backup folder, never lost; a recording is deleted only when it is a
real folder directly in its run root, nothing in it was written in the guard time and no process uses it.
  python3 -m pytest -q probe/test_basir_actions.py"""
import base64, json, os, shutil, subprocess, sys, tempfile, time, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ACTIONS = os.path.join(HERE, "basir_actions.py")
PROBE = os.path.join(HERE, "basir_probe.py")


def run_ops(root, ops):
    req = base64.b64encode(json.dumps({"ops": ops, "stamp": "20261108-120000"}).encode()).decode()
    out = subprocess.run([sys.executable, "-I", "-B", ACTIONS, "--request", req, "--root", root],
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
    return json.loads(out.stdout.decode())


def write(root, path, text="x"):
    p = root + path
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "w") as f:
        f.write(text)
    return p


def age(root, path, seconds):
    """Make a folder and everything in it look <seconds> old."""
    t = time.time() - seconds
    for d, dirs, files in os.walk(root + path):
        for n in dirs + files:
            os.utime(os.path.join(d, n), (t, t))
    os.utime(root + path, (t, t))


RUNS = "/home/vns/Desktop/moj/Basir_HIL_x/run_outputs"


class Remove(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.root, ignore_errors=True)

    def test_trash_keeps_the_config(self):
        cfg = "/home/vns/Desktop/moj/Basir_HIL_x/config/old.cfg"
        write(self.root, cfg, "[map]\nlens_cx = 1\n")
        dst = "/home/vns/Desktop/moj/Basir_HIL_x/config/.deleted_20261108-120000/old.cfg"
        r = run_ops(self.root, [{"op": "trash_file", "path": cfg, "dst": dst}])
        self.assertTrue(r["ok"], r)
        self.assertFalse(os.path.exists(self.root + cfg))
        with open(self.root + dst) as f:
            self.assertEqual(f.read(), "[map]\nlens_cx = 1\n")
        # a second file of the same name never overwrites the backup
        write(self.root, cfg, "new")
        r = run_ops(self.root, [{"op": "trash_file", "path": cfg, "dst": dst}])
        self.assertFalse(r["ok"])
        self.assertIn("already exists", r["error"])
        self.assertTrue(os.path.exists(self.root + cfg))

    def test_delete_an_old_recording(self):
        run = RUNS + "/run_20260907_101912_150"
        write(self.root, run + "/frames_log.tsv", "h\n")
        write(self.root, run + "/frames/frame_000001.jpg", "jpg")
        age(self.root, run, 3600)
        r = run_ops(self.root, [{"op": "delete_dir", "path": run, "root": RUNS, "guard_s": 30}])
        self.assertTrue(r["ok"], r)
        self.assertFalse(os.path.exists(self.root + run))
        self.assertTrue(os.path.isdir(self.root + RUNS), "the run root stays")

    def test_a_recording_being_written_stays(self):
        run = RUNS + "/run_20260907_101912_151"
        write(self.root, run + "/frames_log.tsv", "h\n")
        age(self.root, run, 3600)
        write(self.root, run + "/frames/frame_000002.jpg", "jpg")      # just written
        r = run_ops(self.root, [{"op": "delete_dir", "path": run, "root": RUNS, "guard_s": 30}])
        self.assertFalse(r["ok"])
        self.assertIn("may still be recording", r["error"])
        self.assertTrue(os.path.exists(self.root + run + "/frames_log.tsv"))

    def test_a_recording_held_open_stays(self):
        run = RUNS + "/run_20260907_101912_152"
        p = write(self.root, run + "/basir.log", "log\n")
        age(self.root, run, 3600)
        holder = subprocess.Popen([sys.executable, "-c", "import sys,time; f=open(sys.argv[1]); time.sleep(30)", p])
        try:
            time.sleep(0.5)
            r = run_ops(self.root, [{"op": "delete_dir", "path": run, "root": RUNS, "guard_s": 30}])
        finally:
            holder.kill()
            holder.wait()
        self.assertFalse(r["ok"])
        self.assertIn("in use by process", r["error"])
        self.assertTrue(os.path.exists(p))

    def test_only_a_real_folder_directly_in_the_root(self):
        run = RUNS + "/run_a"
        write(self.root, run + "/x", "x")
        age(self.root, run, 3600)
        for bad in ({"path": RUNS, "root": RUNS}, {"path": run + "/x", "root": RUNS},
                    {"path": "/home/vns/elsewhere/run_a", "root": RUNS}, {"path": RUNS + "/..", "root": RUNS}):
            r = run_ops(self.root, [dict(bad, op="delete_dir", guard_s=30)])
            self.assertFalse(r["ok"], bad)
        os.symlink(self.root + run, self.root + RUNS + "/run_link")
        r = run_ops(self.root, [{"op": "delete_dir", "path": RUNS + "/run_link", "root": RUNS, "guard_s": 30}])
        self.assertFalse(r["ok"])
        self.assertTrue(os.path.exists(self.root + run + "/x"), "a link is never followed into its target")


class Archive(unittest.TestCase):
    """Setting configs aside and bringing them back: a rename into the archive, never an overwrite, never a delete."""

    M = "/home/vns/Desktop/moj"

    def setUp(self):
        self.root = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.root, ignore_errors=True)

    def test_files_and_folders_go_and_come_back(self):
        c = self.M + "/Basir_HIL_x/config"
        a = self.M + "/.config_archive/Basir_HIL_x_20261108-120000"
        write(self.root, c + "/kashan.cfg", "[a]\nb = 1\n")
        write(self.root, c + "/.deleted_20261101-101010/old.cfg", "[old]\n")
        r = run_ops(self.root, [{"op": "archive_move", "path": c + "/kashan.cfg", "dst": a + "/kashan.cfg"},
                                {"op": "archive_move", "path": c + "/.deleted_20261101-101010", "dst": a + "/.deleted_20261101-101010"}])
        self.assertTrue(r["ok"], r)
        self.assertEqual(os.listdir(self.root + c), [])
        with open(self.root + a + "/.deleted_20261101-101010/old.cfg") as f:
            self.assertEqual(f.read(), "[old]\n")
        # a name taken again in config/ is never overwritten by the archive's copy
        write(self.root, c + "/kashan.cfg", "new")
        r = run_ops(self.root, [{"op": "archive_move", "path": a + "/kashan.cfg", "dst": c + "/kashan.cfg"}])
        self.assertFalse(r["ok"])
        self.assertIn("already exists", r["error"])
        os.unlink(self.root + c + "/kashan.cfg")
        r = run_ops(self.root, [{"op": "archive_move", "path": a + "/kashan.cfg", "dst": c + "/kashan.cfg"},
                                {"op": "rmdir_empty", "path": a}])
        self.assertTrue(r["ok"], r)
        self.assertEqual(r["results"][1]["removed"], False, "the .deleted folder is still in it")
        r = run_ops(self.root, [{"op": "archive_move", "path": a + "/.deleted_20261101-101010", "dst": c + "/.deleted_20261101-101010"},
                                {"op": "rmdir_empty", "path": a}])
        self.assertTrue(r["ok"] and r["results"][1]["removed"], r)
        self.assertFalse(os.path.exists(self.root + a))
        # a vanished source is an error, not a silent skip
        r = run_ops(self.root, [{"op": "archive_move", "path": c + "/gone.cfg", "dst": a + "/gone.cfg"}])
        self.assertFalse(r["ok"])

    def test_an_edit_keeps_its_copy_in_the_archive(self):
        import hashlib
        cfg = self.M + "/Basir_HIL_x/config/serial_hil_imx_flight.cfg"
        write(self.root, cfg, "[map]\nlens_cx = 1\n")
        md5 = hashlib.md5(b"[map]\nlens_cx = 1\n").hexdigest()
        bdir = self.M + "/.config_archive/Basir_HIL_x_backups"
        r = run_ops(self.root, [{"op": "write_file", "path": cfg, "content_b64": base64.b64encode(b"[map]\nlens_cx = 2\n").decode(),
                                 "expect_md5": md5, "backup_dir": bdir}])
        self.assertTrue(r["ok"], r)
        self.assertEqual(os.listdir(self.root + self.M + "/Basir_HIL_x/config"), ["serial_hil_imx_flight.cfg"], "no copy beside it")
        self.assertEqual(r["results"][0]["backup"], bdir + "/serial_hil_imx_flight.cfg.20261108-120000.station.bak")
        with open(self.root + r["results"][0]["backup"]) as f:
            self.assertEqual(f.read(), "[map]\nlens_cx = 1\n")


class Sizes(unittest.TestCase):
    def test_size_of_a_recording(self):
        root = tempfile.mkdtemp()
        try:
            run = RUNS + "/run_b"
            write(root, run + "/frames_log.tsv", "a" * 100)
            for i in range(3):
                write(root, run + "/frames/frame_%06d.jpg" % i, "b" * 10)
            age(root, run, 120)
            out = subprocess.run([sys.executable, "-I", "-B", PROBE, "--root", root, "--sections", "none", "--size", run,
                                  "--size", RUNS + "/missing"], stdout=subprocess.PIPE, check=True)
            sizes = json.loads(out.stdout.decode())["sizes"]
            self.assertEqual((sizes[0]["bytes"], sizes[0]["files"], sizes[0]["images"], sizes[0]["complete"]), (130, 4, 3, True))
            self.assertGreater(sizes[0]["newest_age_s"], 100)
            self.assertFalse(sizes[1]["exists"])
        finally:
            shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
