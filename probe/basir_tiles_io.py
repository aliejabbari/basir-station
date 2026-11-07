# -*- coding: utf-8 -*-
"""
Receiving and sending map tiles on a board, so that a copy can never leave a bad tile behind.

The old way to receive a copy was `tar -xf -` into the tile tree. A copy that was killed, cancelled or
lost its cable left the last file truncated under its final name, and every later comparison counted
it as present: BASIR then met a tile cv::imdecode cannot read, over exactly the ground it was sent
for. A tile a downloader had saved from an HTTP error page went across just the same.

This file is the board's end of a copy. BASIR Station runs it with `python3 -c` (stdin carries the
data):

  --recv ROOT [--tiles|--files] [--overwrite] [--sync group|file|none]
      stdin: a tar stream from the station. After every file the station sends a `.basir-md5`
      member with the md5 of the source file, and `.basir-end` at the very end. Each file is checked
      (tiles: a 256x256 JPEG or PNG that is complete), written as `.<name>.part` beside its final
      name, compared with the source md5, and only then renamed to its final name, a group at a
      time after the file system has been synced, so even a power cut leaves either the whole tile
      or none. A file that is already there and good is kept unless --overwrite.
      stdout, one line per file:   ok REL MD5 | have REL MD5 | bad REL REASON | mismatch REL GOT WANT
      and a last line             end {json counts}
  --send ROOT [--tiles|--files]
      stdin: relative paths, one per line. stdout, per file:
        F <size> REL \\n <size bytes> M <md5> \\n     a good file
        R REL REASON \\n                             refused here (not a good tile)
        V REL \\n                                    vanished (not there any more)
      fields separated by tabs; a last line E {json counts}.
  --check FILE...   print the verdict on each file (for people and tests).

Standard library only, Python 3.6 and newer (JetPack 4).
"""

import hashlib
import io
import json
import os
import re
import signal
import struct
import sys
import zlib

TILE = 256
TILE_MAX = 8 << 20            # a 256x256 tile is never this big; a bigger one is not a tile
SIDECAR = ".basir-md5"
END = ".basir-end"
TILE_NAME = re.compile(r"^\d{1,2}/\d{1,9}/\d{1,9}\.(png|jpg|jpeg|webp)$")
PNG_SIG = b"\x89PNG\r\n\x1a\n"
SOF = set(range(0xC0, 0xD0)) - {0xC4, 0xC8, 0xCC}


# ───────────────────────────── what a good tile is ─────────────────────────────
def check_tile(data, size=TILE):
    """None for a tile BASIR can decode, else a short reason code.

    BASIR reads `<z>/<x>/<y>.png` with cv::imdecode and accepts JPEG (most tiles here are JPEG data
    named .png) or PNG. The checks are structural and cheap: the whole marker/chunk chain is walked,
    the image size read from it, and the end of the image must be there (JPEG EOI, PNG IEND), which
    is what a truncated file lacks."""
    n = len(data)
    if n == 0:
        return "empty"
    if data[:3] == b"\xff\xd8\xff":
        return _check_jpeg(data, size)
    if data[:8] == PNG_SIG:
        return _check_png(data, size)
    head = data[:256].lstrip().lower()
    if head[:1] == b"<" or b"html" in head or head[:1] == b"{":
        return "html"
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "webp"
    if data[:3] == b"GIF":
        return "gif"
    return "not_an_image"


def _check_jpeg(data, size):
    end = len(data)
    while end > 4 and data[end - 1] == 0:      # zero padding after EOI is harmless
        end -= 1
    if data[end - 2:end] != b"\xff\xd9":
        return "truncated"
    pos, dims = 2, None
    while True:
        if pos + 4 > end:
            return "truncated"
        if data[pos] != 0xFF:
            return "bad_marker"
        m = data[pos + 1]
        if m == 0xFF:                          # fill byte
            pos += 1
            continue
        if m == 0x01 or 0xD0 <= m <= 0xD7:
            pos += 2
            continue
        if m == 0xD9:
            return "no_image"
        seg = struct.unpack(">H", data[pos + 2:pos + 4])[0]
        if seg < 2 or pos + 2 + seg > end:
            return "truncated"
        if m in SOF:
            if seg < 8:
                return "bad_marker"
            h, w = struct.unpack(">HH", data[pos + 5:pos + 9])
            comps = data[pos + 9]
            dims = (w, h)
            if comps not in (1, 3):
                return "components:%d" % comps
        if m == 0xDA:
            break
        pos += 2 + seg
    if dims is None:
        return "no_sof"
    if dims != (size, size):
        return "size:%dx%d" % dims
    if pos + 2 + seg >= end - 2:
        return "truncated"
    return None


def _check_png(data, size):
    n = len(data)
    pos, first, idat = 8, True, False
    while True:
        if pos + 12 > n:
            return "truncated"
        ln, kind = struct.unpack(">I4s", data[pos:pos + 8])
        if pos + 12 + ln > n:
            return "truncated"
        body = data[pos + 4:pos + 8 + ln]
        crc = struct.unpack(">I", data[pos + 8 + ln:pos + 12 + ln])[0]
        if zlib.crc32(body) & 0xFFFFFFFF != crc:
            return "png_crc"
        if first:
            if kind != b"IHDR" or ln != 13:
                return "bad_png"
            w, h = struct.unpack(">II", data[pos + 8:pos + 16])
            if (w, h) != (size, size):
                return "size:%dx%d" % (w, h)
            first = False
        elif kind == b"IDAT":
            idat = True
        elif kind == b"IEND":
            rest = data[pos + 12 + ln:]
            if rest.strip(b"\0"):
                return "trailing_data"
            return None if idat else "no_idat"
        pos += 12 + ln


def check_file(head, size_bytes, rel):
    """A non-tile file (DEM): not empty, and a TIFF when it says it is one."""
    if size_bytes == 0:
        return "empty"
    low = rel.lower()
    if low.endswith((".tif", ".tiff")) and head[:4] not in (b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"):
        return "not_a_tiff"
    return None


def safe_rel(name, tiles):
    """A relative path that stays inside the root, or None."""
    if name.startswith("./"):
        name = name[2:]
    if not name or name.startswith("/") or "\\" in name or "\0" in name or "\n" in name or "\t" in name:
        return None
    parts = name.split("/")
    if any(p in ("", ".", "..") for p in parts):
        return None
    if tiles and not TILE_NAME.match(name):
        return None
    return name


def part_of(path):
    d, b = os.path.split(path)
    return os.path.join(d, "." + b + ".part")


# ───────────────────────────── receiving ─────────────────────────────
class Member(object):
    __slots__ = ("name", "size", "type")

    def __init__(self, name, size, kind):
        self.name, self.size, self.type = name, size, kind

    def isreg(self):
        return self.type in (b"0", b"\0", b"7")


class Ustar(object):
    """A ustar stream read member by member, with exact reads only.

    tarfile's stream mode was measured first: it is correct, but it reads 64 kB ahead (so the last
    tiles of a pause wait for more data) and its header parsing was a third of the receiver's time.
    This reads exactly a header, then exactly the file, and checks every header's checksum."""

    def __init__(self, f):
        self.f = f
        self.left = 0
        self.pad = 0

    def _exact(self, n):
        b = self.f.read(n)
        if len(b) != n:
            raise EOFError("unexpected end of data")
        return b

    def _skip(self, n):
        while n > 0:
            b = self.f.read(min(n, 1 << 20))
            if not b:
                raise EOFError("unexpected end of data")
            n -= len(b)

    def read(self, n=-1):
        """Up to n bytes of the current member (all of it with n < 0); short only at its end."""
        if n < 0 or n > self.left:
            n = self.left
        if n == 0:
            return b""
        b = self._exact(n)
        self.left -= n
        return b

    def __iter__(self):
        long_name = None
        while True:
            self._skip(self.left + self.pad)
            self.left = self.pad = 0
            h = self.f.read(512)
            if not h:
                return
            if len(h) < 512:
                raise EOFError("unexpected end of data")
            if not h.strip(b"\0"):
                return
            try:
                chk = int(h[148:156].strip(b" \0") or b"0", 8)
                size = int(h[124:136].strip(b" \0") or b"0", 8)
            except ValueError:
                raise ValueError("bad tar header")
            if sum(h) - sum(h[148:156]) + 256 != chk:
                raise ValueError("bad tar header checksum")
            kind = h[156:157]
            name = h[0:100].split(b"\0", 1)[0]
            if h[257:262] == b"ustar":
                prefix = h[345:500].split(b"\0", 1)[0]
                if prefix:
                    name = prefix + b"/" + name
            self.left, self.pad = size, (-size) % 512
            if kind in (b"L", b"x", b"g"):
                data = self.read(size)
                if kind == b"L":
                    long_name = data.split(b"\0", 1)[0]
                elif kind == b"x":
                    for rec in data.split(b"\n"):
                        k, _, v = rec.partition(b"=")
                        if k.endswith(b" path"):
                            long_name = v
                continue
            if long_name is not None:
                name, long_name = long_name, None
            yield Member(name.decode("utf-8", "surrogateescape"), size, kind)


class Stop(Exception):
    pass


_STATE = {"critical": False, "stop": False}


def _stop(signum, frame):
    # never in the middle of the renames: a group is either renamed whole or the stop waits for it
    if _STATE["critical"]:
        _STATE["stop"] = True
        return
    raise Stop()


class Receiver(object):
    def __init__(self, root, tiles=True, overwrite=False, sync="group", out=None,
                 group_files=400, group_bytes=16 << 20):
        self.root = root
        self.tiles = tiles
        self.overwrite = overwrite
        self.sync = sync
        self.out = out or sys.stdout
        self.group_files, self.group_bytes = group_files, group_bytes
        self.counts = {"ok": 0, "have": 0, "bad": 0, "mismatch": 0, "bytes": 0}
        self.pending = None           # the file waiting for its md5: (kind, rel, part, final, md5, size)
        self.group = []               # verified, waiting for the sync before their rename
        self.group_size = 0
        self.dirs = set()
        self.current = None           # a .part being written right now
        self.complete = False
        os.makedirs(root, exist_ok=True)
        self.real_root = os.path.realpath(root)
        self._syncfs = None
        if sync == "group":
            try:
                import ctypes
                libc = ctypes.CDLL(None, use_errno=True)
                f = libc.syncfs
                fd = os.open(root, os.O_RDONLY)
                self._syncfs = (f, fd)
            except (OSError, AttributeError, ImportError):
                self._syncfs = None

    def line(self, *fields):
        self.out.write("\t".join(str(f) for f in fields) + "\n")

    def _dir(self, final):
        d = os.path.dirname(final)
        if d not in self.dirs:
            os.makedirs(d, exist_ok=True)
            real = os.path.realpath(d)
            if real != self.real_root and not real.startswith(self.real_root + os.sep):
                raise ValueError("outside")
            self.dirs.add(d)

    def bad(self, rel, reason):
        self.counts["bad"] += 1
        self.line("bad", rel, reason)

    def member(self, tf, m):
        """One file of the stream (its md5 comes in the next member)."""
        self.drop_pending("no_checksum")
        rel = safe_rel(m.name, self.tiles)
        if not m.isreg():
            self.pending = ("skip", m.name)
            if rel:
                self.bad(rel, "not_a_file")
            return
        if rel is None:
            self.pending = ("skip", m.name)
            self.bad(m.name.replace("\t", " ").replace("\n", " "), "unsafe_name")
            return
        final = os.path.join(self.root, *rel.split("/"))
        try:
            self._dir(final)
        except (OSError, ValueError) as e:
            self.pending = ("skip", rel)
            self.bad(rel, "dir:%s" % (getattr(e, "strerror", None) or e))
            return
        if self.tiles and m.size > TILE_MAX:
            self.pending = ("skip", rel)
            self.bad(rel, "too_big")
            return
        f = tf
        if self.tiles:
            data = f.read()
            why = check_tile(data)
            if why:
                self.pending = ("skip", rel)
                self.bad(rel, why)
                return
            if not self.overwrite and os.path.exists(final):
                try:
                    with open(final, "rb") as fh:
                        old = fh.read(TILE_MAX + 1)
                    if check_tile(old) is None:
                        self.pending = ("have", rel, hashlib.md5(old).hexdigest())
                        return
                except OSError:
                    pass
            part = part_of(final)
            self.current = part
            with open(part, "wb") as fh:
                fh.write(data)
                if self.sync == "file":
                    fh.flush()
                    os.fsync(fh.fileno())
            self.current = None
            self.pending = ("part", rel, part, final, hashlib.md5(data).hexdigest(), len(data))
            return
        # a big file: streamed to disk with its md5 on the way
        if not self.overwrite and os.path.exists(final) and os.path.getsize(final) == m.size:
            h = hashlib.md5()
            with open(final, "rb") as fh:
                for b in iter(lambda: fh.read(1 << 20), b""):
                    h.update(b)
            self.pending = ("have", rel, h.hexdigest())
            while f.read(1 << 20):
                pass
            return
        part = part_of(final)
        self.current = part
        h, got, head = hashlib.md5(), 0, b""
        with open(part, "wb") as fh:
            for b in iter(lambda: f.read(1 << 20), b""):
                if not head:
                    head = b[:16]
                h.update(b)
                fh.write(b)
                got += len(b)
            if self.sync == "file":
                fh.flush()
                os.fsync(fh.fileno())
        self.current = None
        if got != m.size:
            raise EOFError("unexpected end of data")
        why = check_file(head, got, rel)
        if why:
            os.unlink(part)
            self.pending = ("skip", rel)
            self.bad(rel, why)
            return
        self.pending = ("part", rel, part, final, h.hexdigest(), got)

    def checksum(self, want):
        p, self.pending = self.pending, None
        if p is None or p[0] == "skip":
            return
        if p[0] == "have":
            self.counts["have"] += 1
            self.line("have", p[1], p[2])
            return
        _, rel, part, final, md5, size = p
        if want != md5:
            self._unlink(part)
            if want == "broken":
                self.bad(rel, "source_broken")
            else:
                self.counts["mismatch"] += 1
                self.line("mismatch", rel, md5, want)
            return
        self.group.append((rel, part, final, md5, size))
        self.group_size += size
        if len(self.group) >= self.group_files or self.group_size >= self.group_bytes:
            self.commit()

    def drop_pending(self, why):
        p, self.pending = self.pending, None
        if p and p[0] == "part":
            self._unlink(p[2])
            self.bad(p[1], why)

    def _unlink(self, path):
        try:
            os.unlink(path)
        except OSError:
            pass

    def flush_fs(self):
        if self.sync == "group":
            if self._syncfs:
                f, fd = self._syncfs
                f(fd)
            else:
                os.sync()

    def commit(self):
        """Make the group's data durable, then give the files their final names."""
        if not self.group:
            return
        was = _STATE["critical"]
        _STATE["critical"] = True
        try:
            self.flush_fs()
            while self.group:
                rel, part, final, md5, size = self.group.pop(0)
                os.replace(part, final)
                self.counts["ok"] += 1
                self.counts["bytes"] += size
                self.line("ok", rel, md5)
            self.group_size = 0
            self.out.flush()
        finally:
            _STATE["critical"] = was
        if _STATE["stop"] and not was:
            raise Stop()

    def run(self, stream):
        import time
        t0 = time.time()
        err = ""
        try:
            tf = Ustar(stream)
            for m in tf:
                if m.name == SIDECAR:
                    self.checksum(tf.read(64).decode("ascii", "replace").strip())
                elif m.name == END:
                    self.drop_pending("no_checksum")
                    self.complete = True
                else:
                    self.member(tf, m)
        except Stop:
            err = "stopped"
        except (ValueError, EOFError) as e:
            err = "stream: %s" % e
        except OSError as e:
            err = "io: %s" % e
        finally:
            _STATE["critical"] = True
            if self.current:
                self._unlink(self.current)
            self.drop_pending("incomplete")
            try:
                self.commit()
                self.flush_fs()      # the last renames too
            except OSError as e:
                err = err or "io: %s" % e
        self.counts["complete"] = self.complete
        self.counts["error"] = err
        self.counts["secs"] = round(time.time() - t0, 3)
        self.line("end", json.dumps(self.counts, separators=(",", ":")))
        self.out.flush()
        return 0 if self.complete and not err else 3


# ───────────────────────────── sending ─────────────────────────────
def send(root, tiles, names, out):
    counts = {"sent": 0, "refused": 0, "vanished": 0, "bytes": 0}
    w = out.write
    for rel in names:
        rel = rel.rstrip("\r")
        if not rel:
            continue
        if safe_rel(rel, False) is None:
            w(("R\t%s\tunsafe_name\n" % rel.replace("\t", " ")).encode("utf-8", "replace"))
            counts["refused"] += 1
            continue
        path = os.path.join(root, *rel.split("/"))
        brel = rel.encode("utf-8", "surrogateescape")
        try:
            if tiles:
                with open(path, "rb") as fh:
                    data = fh.read(TILE_MAX + 1)
                why = "too_big" if len(data) > TILE_MAX else check_tile(data)
                if why:
                    w(b"R\t" + brel + b"\t" + why.encode() + b"\n")
                    counts["refused"] += 1
                    continue
                w(b"F\t%d\t" % len(data) + brel + b"\n")
                w(data)
                w(b"M\t" + hashlib.md5(data).hexdigest().encode() + b"\n")
                counts["sent"] += 1
                counts["bytes"] += len(data)
                continue
            with open(path, "rb") as fh:
                size = os.fstat(fh.fileno()).st_size
                head = fh.read(16)
                why = check_file(head, size, rel)
                if why:
                    w(b"R\t" + brel + b"\t" + why.encode() + b"\n")
                    counts["refused"] += 1
                    continue
                w(b"F\t%d\t" % size + brel + b"\n")
                h, left, first = hashlib.md5(), size, head
                while left > 0:
                    b, first = (first or fh.read(min(left, 1 << 20))), b""
                    if not b:
                        break
                    b = b[:left]
                    h.update(b)
                    w(b)
                    left -= len(b)
                if left > 0:                       # shrank while being read: pad, and say so
                    while left > 0:
                        k = min(left, 1 << 20)
                        w(b"\0" * k)
                        left -= k
                    w(b"X\tshrank\n")
                    counts["refused"] += 1
                    continue
                w(b"M\t" + h.hexdigest().encode() + b"\n")
                counts["sent"] += 1
                counts["bytes"] += size
        except FileNotFoundError:
            w(b"V\t" + brel + b"\n")
            counts["vanished"] += 1
        except OSError as e:
            w(b"R\t" + brel + b"\t" + ("io:%s" % e.strerror).encode("utf-8", "replace") + b"\n")
            counts["refused"] += 1
    w(("E\t%s\n" % json.dumps(counts, separators=(",", ":"))).encode())
    out.flush()
    return 0


def main(argv):
    if len(argv) >= 3 and argv[1] in ("--recv", "--send"):
        root = argv[2]
        opts = argv[3:]
        tiles = "--files" not in opts
        if argv[1] == "--send":
            names = sys.stdin.buffer.read().decode("utf-8", "surrogateescape").split("\n")
            return send(root, tiles, names, sys.stdout.buffer)
        sync = "group"
        if "--sync" in opts:
            sync = opts[opts.index("--sync") + 1]
        for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
            signal.signal(s, _stop)
        signal.signal(signal.SIGPIPE, signal.SIG_DFL)
        r = Receiver(root, tiles=tiles, overwrite="--overwrite" in opts, sync=sync)
        # a large buffer: the stream comes in SSH-sized pieces and a tile is read in two or three calls
        return r.run(io.open(sys.stdin.fileno(), "rb", buffering=1 << 20, closefd=False))
    if len(argv) >= 3 and argv[1] == "--check":
        bad = 0
        for p in argv[2:]:
            with open(p, "rb") as fh:
                why = check_tile(fh.read(TILE_MAX + 1))
            bad += why is not None
            print("%s\t%s" % (p, why or "ok"))
        return 1 if bad else 0
    sys.stderr.write(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
