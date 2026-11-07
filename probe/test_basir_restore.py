#!/usr/bin/env python3
"""Tests of basir_restore.py's archive listing on the dev PC (no board): names that tar -tv prints escaped
(a backslash, a newline, a tab, a quote, Persian under the C locale, a symlink to such a name) are read back as
the real names, so a whole extraction verifies and a file really missing is still reported.
  python3 -m pytest -q probe/test_basir_restore.py"""
import json, os, shutil, subprocess, sys, tempfile, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "basir_restore.py")
sys.path.insert(0, HERE)
import basir_restore as br  # noqa: E402

NAMES = ["VINS-Mono: A Robust\\^JVisual.pdf", "new\nline", "فارسی نام.txt", "tab\there", 'q"x', "back\\slash\\n",
         "sp ace", "pct%s", "oct\\101"]


class Unescape(unittest.TestCase):
    def test_plain_names_unchanged(self):
        self.assertEqual(br.unescape("a/b c.txt"), "a/b c.txt")

    def test_escapes(self):
        self.assertEqual(br.unescape("a\\\\^Jb"), "a\\^Jb")
        self.assertEqual(br.unescape("x\\ny\\tz"), "x\ny\tz")
        self.assertEqual(br.unescape("\\331\\201"), "ف")


@unittest.skipUnless(shutil.which("zstd"), "zstd")
class Verify(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        d = os.path.join(self.tmp, "src", "home", "vns", "d")
        os.makedirs(d)
        for n in NAMES:
            with open(os.path.join(d, n), "w") as f:
                f.write("x" * 7)
        os.symlink(NAMES[0], os.path.join(d, "link\\to"))
        self.archive = os.path.join(self.tmp, "a.tar.zst")
        subprocess.check_call(["tar", "-I", "zstd", "-cf", self.archive, "-C", os.path.join(self.tmp, "src"), "home"])
        self.root = os.path.join(self.tmp, "root")
        os.makedirs(self.root)
        subprocess.check_call(["tar", "-I", "zstd", "-xpf", self.archive, "-C", self.root])

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def verify(self, locale):
        env = dict(os.environ, LC_ALL=locale)
        out = subprocess.run([sys.executable, SCRIPT, "verify", self.archive, self.root], env=env, stdout=subprocess.PIPE)
        return json.loads(out.stdout.decode())

    def test_whole_extraction_verifies(self):
        for loc in ("C", "C.UTF-8"):
            r = self.verify(loc)
            self.assertTrue(r["ok"], (loc, r))
            self.assertEqual(r["checked"], len(NAMES) + 1 + 3)  # the files, the link, home, home/vns, home/vns/d

    def test_missing_file_reported(self):
        os.remove(os.path.join(self.root, "home", "vns", "d", "فارسی نام.txt"))
        r = self.verify("C")
        self.assertFalse(r["ok"])
        self.assertEqual(r["first_missing"], ["home/vns/d/فارسی نام.txt"])


@unittest.skipUnless(shutil.which("zstd"), "zstd")
class Parents(unittest.TestCase):
    """An archive of ~/Desktop/moj/<build> without entries for ~/Desktop and ~/Desktop/moj (as the board
    copies are made): those folders are reported until they exist as the user's."""
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        b = os.path.join(self.tmp, "src", "home", "vns", "Desktop", "moj", "Basir_HIL_x")
        os.makedirs(b)
        with open(os.path.join(b, "f"), "w") as f:
            f.write("x")
        self.archive = os.path.join(self.tmp, "a.tar.zst")
        subprocess.check_call(["tar", "-I", "zstd", "-cf", self.archive, "-C", os.path.join(self.tmp, "src"),
                               "--no-recursion", "home/vns/Desktop/moj/Basir_HIL_x", "home/vns/Desktop/moj/Basir_HIL_x/f"])
        self.root = os.path.join(self.tmp, "root")
        os.makedirs(self.root)

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_missing_parents_listed_then_none(self):
        r = br.parents(self.archive, self.root, "vns")
        self.assertEqual(r["dirs"], ["home/vns", "home/vns/Desktop", "home/vns/Desktop/moj"])
        for d in r["dirs"]:
            os.makedirs(os.path.join(self.root, d), exist_ok=True)
        self.assertEqual(br.parents(self.archive, self.root, "vns")["dirs"], [])

    def test_other_users_home_ignored(self):
        self.assertEqual(br.parents(self.archive, self.root, "someone")["dirs"], [])


if __name__ == "__main__":
    unittest.main()
