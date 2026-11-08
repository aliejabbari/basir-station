#!/usr/bin/env python3
"""Tests of basir_feed.py, the board side of the ground-control view, on a fake board (--root): it finds the run
folder through the BASIR process's open files, sends each file's header and its last rows, then only complete new
lines (a partial line waits for its end), starts a truncated file again from its header, follows a restarted BASIR
into its new folder and says when BASIR is gone.
  python3 -m pytest -q probe/test_basir_feed.py"""
import json, os, shutil, subprocess, sys, tempfile, time, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import basir_feed as bf  # noqa: E402

MAIN_H = "frame_index\tmohajer_frame_counter\tcamera_unix_sec\tfus_lat_deg\tfus_lon_deg\tbasir_status"
CLS_H = "frame_index\ttimestamp_sec\tran\treason\tevaluated\tfix\taccepted"
TX_H = "wall_unix_sec\twrite_ok\tstatus\tquality\ttime_sec\tlat_deg\tlon_deg"


def row(i):
    return "%d\t%d\t%.3f\t33.9\t51.5\tMATCH" % (i, i * 10, 100.0 + i * 0.1)


class FakeBoard(object):
    def __init__(self):
        self.root = tempfile.mkdtemp(prefix="feed_")

    def path(self, p):
        return self.root + p

    def write(self, p, text, mode="w"):
        os.makedirs(os.path.dirname(self.path(p)), exist_ok=True)
        with open(self.path(p), mode) as f:
            f.write(text)

    def process(self, pid, start, run_dir, files, cfg_arg="config/serial_hil.cfg"):
        d = "/proc/%d" % pid
        self.write(d + "/comm", "basir\n")
        # /proc/<pid>/stat: field 22 is the start time (fields 5..21 between it and the ppid)
        self.write(d + "/stat", "%d (basir) S 1 " % pid + " ".join(["0"] * 17) + " %d 0 0\n" % start)
        self.write(d + "/cmdline", "/home/vns/Basir_HIL/build/basir\0%s\0--no-viz\0" % cfg_arg)
        os.makedirs(self.path(d + "/fd"), exist_ok=True)
        os.symlink("/home/vns/Basir_HIL", self.path(d + "/cwd"))
        for n, f in enumerate(files):
            os.symlink(run_dir + "/" + f, self.path(d + "/fd/%d" % (3 + n)))
        # a few descriptors that are no run files
        os.symlink("/dev/ttyTHS1", self.path(d + "/fd/0"))
        os.symlink("socket:[1234]", self.path(d + "/fd/1"))

    def kill(self, pid):
        shutil.rmtree(self.path("/proc/%d" % pid))

    def close(self):
        shutil.rmtree(self.root, ignore_errors=True)


class Discovery(unittest.TestCase):
    def setUp(self):
        self.b = FakeBoard()
        bf.ROOT = self.b.root

    def tearDown(self):
        bf.ROOT = ""
        self.b.close()

    def test_the_run_folder_from_the_open_files(self):
        run = "/home/vns/out/run_20261108_112707"
        for f, h in (("basir_poori_hil.tsv", MAIN_H), ("basir_poori_hil_classical.tsv", CLS_H), ("basir_poori_tx.tsv", TX_H),
                     ("basir_tx_sent.tsv", "wall_unix_sec\tvalid_LL\tlat_x1e7"), ("basir_poori_hil_ground_speed.tsv", "x"),
                     ("basir.log", "")):
            self.b.write(run + "/" + f, h + "\n")
        self.b.write(run + "/config_used.cfg", "[poori]\nenabled = true\n")
        self.b.process(4321, 9000, run, ["basir_poori_hil.tsv", "basir_poori_hil_classical.tsv", "basir_poori_tx.tsv",
                                         "basir_tx_sent.tsv", "basir_poori_hil_ground_speed.tsv", "basir.log"])
        self.b.write("/proc/77/comm", "python3\n")
        self.assertEqual(bf.find_basir(), 4321)
        files, run_dir, cfg = bf.run_files(4321)
        self.assertEqual(run_dir, run)
        self.assertEqual(cfg, run + "/config_used.cfg")
        self.assertEqual(files, {"main": run + "/basir_poori_hil.tsv", "classical": run + "/basir_poori_hil_classical.tsv",
                                 "poori_tx": run + "/basir_poori_tx.tsv", "tx_sent": run + "/basir_tx_sent.tsv",
                                 "log": run + "/basir.log"})

    def test_without_a_run_archive_the_config_comes_from_the_command_line(self):
        out = "/home/vns/Desktop/Important_temp"
        self.b.write(out + "/basir_serial_hil_python_like.tsv", MAIN_H + "\n")
        self.b.write("/home/vns/Basir_HIL/config/serial_hil.cfg", "[map]\nlens_dfov = 87\n")
        self.b.process(55, 100, out, ["basir_serial_hil_python_like.tsv"])
        files, run_dir, cfg = bf.run_files(55)
        self.assertEqual(run_dir, out)
        self.assertEqual(cfg, "/home/vns/Basir_HIL/config/serial_hil.cfg", "argv[1] against the process's cwd")

    def test_the_newest_basir_wins_and_a_zombie_is_none(self):
        self.b.write("/run/a/x.tsv", MAIN_H + "\n")
        self.b.process(10, 500, "/run/a", ["x.tsv"])
        self.b.process(11, 900, "/run/a", ["x.tsv"])
        self.b.process(9, 700, "/run/a", ["x.tsv"])
        self.assertEqual(bf.proc_start(11), 900)
        self.assertEqual(bf.find_basir(), 11, "by start time, whatever order /proc lists them in")
        self.b.write("/proc/11/stat", "11 (basir) Z 1 " + " ".join(["0"] * 17) + " 900 0 0\n")
        self.assertEqual(bf.find_basir(), 9)
        self.assertFalse(bf.alive(11))


class Streaming(unittest.TestCase):
    """The script itself, as the station runs it, against a board whose BASIR writes, restarts and stops."""

    def test_follows_rows_partial_lines_truncation_restart_and_exit(self):
        b = FakeBoard()
        try:
            run1, run2 = "/home/vns/out/run_1", "/home/vns/out/run_2"
            b.write(run1 + "/cls.tsv", MAIN_H + "\n" + "".join(row(i) + "\n" for i in range(600)))
            b.write(run1 + "/cls_classical.tsv", CLS_H + "\n")
            b.write(run1 + "/basir.log", "[10:00:00/INF] start\n")
            b.write(run1 + "/config_used.cfg", "[poori]\nenabled = true\n")
            b.process(100, 1000, run1, ["cls.tsv", "cls_classical.tsv", "basir.log"])
            p = subprocess.Popen([sys.executable, "-u", os.path.join(HERE, "basir_feed.py"), "--root", b.root,
                                  "--interval", "0.05", "--backfill", "50", "--max-seconds", "7"],
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            time.sleep(0.8)
            b.write(run1 + "/cls.tsv", row(600) + "\n" + row(601) + "\n", "a")
            b.write(run1 + "/basir.log", "[10:00:01/INF] ⏱ [5] TOTAL=100ms\n[10:00:01/WRN] Serial+Camera HIL pairer: frame seq=9 unpaired\n", "a")
            time.sleep(0.4)
            b.write(run1 + "/cls.tsv", row(602)[:7], "a")          # half a line
            time.sleep(0.4)
            b.write(run1 + "/cls.tsv", row(602)[7:] + "\n", "a")
            time.sleep(0.4)
            b.write(run1 + "/cls.tsv", MAIN_H + "\n" + row(1) + "\n")  # truncated and written again
            time.sleep(0.5)
            # BASIR restarted: a new process, a new folder
            b.kill(100)
            b.write(run2 + "/cls.tsv", MAIN_H + "\n" + row(7) + "\n")
            b.process(101, 2000, run2, ["cls.tsv"])
            time.sleep(1.5)
            b.write(run2 + "/cls.tsv", row(8) + "\n", "a")
            time.sleep(0.4)
            b.kill(101)                                            # and stopped
            time.sleep(1.6)
            stdout, stderr = p.communicate(timeout=10)
        finally:
            b.close()
        self.assertEqual(stderr.decode(), "")
        msgs = [json.loads(l) for l in stdout.decode().splitlines()]
        kinds = [m["t"] for m in msgs]
        self.assertEqual(kinds[0], "hello")
        runs = [m for m in msgs if m["t"] == "run"]
        self.assertEqual([r["dir"] for r in runs], [run1, run2])
        self.assertEqual(runs[0]["cfg"], "[poori]\nenabled = true\n")
        self.assertEqual(runs[0]["pid"], 100)
        rows = [m for m in msgs if m["t"] == "rows" and m["f"] == "main"]
        # the history: the last 50 rows only, marked as such
        self.assertTrue(rows[0]["bf"])
        self.assertEqual(rows[0]["lines"], [row(i) for i in range(550, 600)])
        live = [l for m in rows[1:] for l in m["lines"]]
        # complete lines only, in order: the half line came once, whole
        self.assertEqual(live[:3], [row(600), row(601), row(602)])
        self.assertIn({"t": "reset", "f": "main"}, msgs)
        after_reset = msgs[msgs.index({"t": "reset", "f": "main"}):]
        hdrs = [m for m in after_reset if m["t"] == "hdr" and m["f"] == "main"]
        self.assertEqual(hdrs[0]["line"], MAIN_H, "a truncated file starts from its header again")
        # the new run's rows, from its own header
        i2 = msgs.index(runs[1])
        tail2 = [l for m in msgs[i2:] if m["t"] == "rows" and m["f"] == "main" for l in m["lines"]]
        self.assertEqual(tail2, [row(7), row(8)])
        # the log: only the lines that say something about the link or a fault
        logs = [l for m in msgs if m["t"] == "log" for l in m["lines"]]
        self.assertEqual(logs, ["[10:00:01/WRN] Serial+Camera HIL pairer: frame seq=9 unpaired"])
        self.assertIn("gone", kinds)
        self.assertFalse([m for m in msgs if m["t"] == "hb"][-1]["alive"])

    def test_a_closed_channel_ends_the_feed(self):
        b = FakeBoard()
        try:
            p = subprocess.Popen([sys.executable, "-u", os.path.join(HERE, "basir_feed.py"), "--root", b.root, "--interval", "0.05"],
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            time.sleep(0.5)
            p.stdout.close()                                        # the station went away
            t0 = time.time()
            p.wait(timeout=5)
            self.assertLess(time.time() - t0, 2.5, "it notices at its next heartbeat")
            self.assertEqual(p.returncode, 0)
        finally:
            b.close()


if __name__ == "__main__":
    unittest.main()
