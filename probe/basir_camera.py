#!/usr/bin/env python3
"""BASIR Station camera server: focus and chessboard calibration of the IMX296, run on the board itself.

One headless process that does what camstream.py (board) + camcal_ui.py + camcal_solve.py (laptop) did, so the
Station only moves small JSON and downscaled JPEGs over its SSH tunnel instead of full-resolution frames:
  camera   BASIR's own Argus pipeline built from the service config's [hil_camera_serial] section (same sensor,
           size, frame rate and flip, so the principal point lands in the image frame BASIR sees). Gain "1 4" by
           default, TNR and edge enhancement off (they move no geometry, but TNR smears a board still settling).
           --fake renders a 5x7 A4 chessboard through a known camera instead (fake_board.py), for tests.
  focus    sharpness (gradient energy over brightness squared) in the centre and four corners, with peak hold.
  calib    the board is found live (contrast stretch, quick check, then full search: the image is hazy, black
           squares read ~80/255); a view is taken when the board is still and its pose is new; views are saved
           losslessly with their corners; "solve" runs plain + object-releasing calibration with honest error bars.
Frames stay on the board; the Station draws all overlays itself from /state (full-resolution pixel coordinates).

  basir_camera.py [--config CFG | --fake] [--port 8091] [--pydir DIR] [--session-root ~/camcal_sessions]

Binds 127.0.0.1 only. Prints one JSON line on stdout when ready ({"ready": true, "port", "opencv", "size"}) or
failed ({"ready": false, "error": "camera_busy"|"pipeline_failed"|"no_numpy"|"port_busy", "detail"}); anything a
library prints goes to stderr. Exits within ~1 s of stdin EOF (the SSH channel closed), SIGTERM, SIGINT or
SIGHUP, after setting the pipeline to NULL so Argus gets the sensor back. stdin is the lifeline: do not feed the
script itself through stdin (python3 - < file) - copy it and run it, or pass --ignore-stdin.
Needs Python 3.6+, numpy; OpenCV (cv2, e.g. an unzipped opencv-python-headless wheel given as --pydir) for
detection, capture and solve - without it focus mode still works and "opencv" is false; gi/GStreamer for the
real camera only.

HTTP (JSON unless stated):
  GET  /state                 everything the page shows; GET /result  calib_result.json or 404
  GET  /preview.jpg?w=960&q=80   latest frame, downscaled, gray JPEG (PNG without cv2/PIL: see Content-Type)
  GET  /crop.jpg?x=&y=&size=400  full-resolution crop centred at x,y (X-Crop: x0,y0,w,h)
  GET  /coverage.png          image area covered by the views so far, quarter resolution, 255 = covered
  POST /mode {"mode": "focus"|"calib"}   /auto {"on": bool}   /capture   /undo   /reset   /solve
  POST /focus_reset           clear the focus peaks
  POST /isp {"gain": "1 4", "exposure_us": "180 8000"}   restart the pipeline with these (real camera)"""
import argparse, glob, json, math, os, re, signal, struct, subprocess, sys, threading, time, zlib
from http.server import HTTPServer, BaseHTTPRequestHandler
from socketserver import ThreadingMixIn


class ThreadingHTTPServer(ThreadingMixIn, HTTPServer):  # http.server has it only from Python 3.7 (JetPack 4 has 3.6)
    daemon_threads = True
from urllib.parse import urlparse, parse_qs

np = cv2 = Gst = None
CV_ERR = ""
OUT_FD = 1
TAIL = []                               # what libraries printed on stdout (Argus errors), for classifying failures
STOP = threading.Event()
VIEW_TARGET = 25
STILL_FRAMES = 2
STILL_MED_PX, STILL_MAX_PX = 1.2, 2.5   # corner motion between frames (100 ms) that still counts as still (hand-held)


def emit(d):
    os.write(OUT_FD, (json.dumps(d) + "\n").encode())


def log(*x):
    try:
        print("basir_camera:", *x, file=sys.stderr, flush=True)
    except (OSError, ValueError):
        pass


def load_libs(pydir=None, no_cv=False):
    """numpy is required (ImportError out of here); cv2 is optional, from --pydir first."""
    global np, cv2, CV_ERR
    if pydir:
        sys.path.insert(0, os.path.abspath(os.path.expanduser(pydir)))
    import numpy
    np = numpy
    if no_cv or os.environ.get("BASIR_CAMERA_NO_OPENCV"):
        CV_ERR = "disabled"
        return
    try:
        import cv2 as c
        c.setNumThreads(2)              # leave the Orin Nano's other cores to the HTTP side and the capture thread
        cv2 = c
    except Exception as e:              # missing, or built against another numpy
        CV_ERR = "%s: %s" % (type(e).__name__, e)


# ---------------------------------------------------------------- image helpers (numpy fallbacks for no-cv2)
def _sep3(a, kv, kh):
    """3x3 separable correlation, BORDER_REFLECT_101 like OpenCV."""
    p = np.pad(a, 1, mode="reflect")
    v = kv[0] * p[:-2] + kv[1] * p[1:-1] + kv[2] * p[2:]
    return kh[0] * v[:, :-2] + kh[1] * v[:, 1:-1] + kh[2] * v[:, 2:]


def _gauss_k(sigma, r):
    k = np.exp(-np.arange(-r, r + 1) ** 2 / (2.0 * sigma * sigma))
    return k / k.sum()


def blur_np(a, sigma):
    r = max(1, int(round(sigma * 3)))
    k = _gauss_k(sigma, r)
    p = np.pad(a, ((r, r), (0, 0)), mode="reflect")
    a = sum(k[i] * p[i:i + a.shape[0]] for i in range(2 * r + 1))
    p = np.pad(a, ((0, 0), (r, r)), mode="reflect")
    return sum(k[i] * p[:, i:i + a.shape[1]] for i in range(2 * r + 1))


def resize(img, w, h):
    if cv2 is not None:
        return cv2.resize(img, (w, h), interpolation=cv2.INTER_AREA)
    H, W = img.shape
    f = min(W // w, H // h)
    if f >= 2:                                    # box-average by the integer part, then nearest
        img = img[:H // f * f, :W // f * f].reshape(H // f, f, W // f, f).mean((1, 3)).astype(np.uint8)
        H, W = img.shape
    ys = ((np.arange(h) + 0.5) * H / h).astype(int)
    xs = ((np.arange(w) + 0.5) * W / w).astype(int)
    return img[ys][:, xs]


def png_gray(a):
    h, w = a.shape

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    raw = np.hstack([np.zeros((h, 1), np.uint8), np.ascontiguousarray(a, np.uint8)]).tobytes()
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 0, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 1)) + chunk(b"IEND", b""))


def encode(img, q):
    if cv2 is not None:
        ok, b = cv2.imencode(".jpg", img, [cv2.IMWRITE_JPEG_QUALITY, int(q)])
        return b.tobytes(), "image/jpeg"
    try:
        import io
        from PIL import Image
        buf = io.BytesIO()
        Image.fromarray(img).save(buf, "JPEG", quality=int(q))
        return buf.getvalue(), "image/jpeg"
    except Exception:
        return png_gray(img), "image/png"


# ---------------------------------------------------------------- frames
class Frames:
    def __init__(s):
        s.cv = threading.Condition()
        s.img, s.seq, s.t, s.fps = None, 0, 0.0, 0.0

    def put(s, img):
        now = time.time()
        with s.cv:
            if s.t:
                dt = now - s.t
                s.fps = 0.8 * s.fps + 0.2 / dt if dt > 0 else s.fps
            s.img, s.seq, s.t = img, s.seq + 1, now
            s.cv.notify_all()

    def wait(s, after, timeout):
        with s.cv:
            s.cv.wait_for(lambda: s.seq != after, timeout=timeout)
            return s.img, s.seq


FR = Frames()


def read_section(path, name):
    out, cur = {}, None
    if not path or not os.path.isfile(path):
        return out
    for line in open(path):
        s = line.strip()
        if not s or s[0] in "#;":
            continue
        if s.startswith("[") and s.endswith("]"):
            cur = s[1:-1].strip()
            continue
        if cur == name and "=" in s:
            k, v = s.split("=", 1)
            out[k.strip()] = v.strip()
    return out


def set_opt(s, key, val):
    pat = re.compile(r'\b%s=("[^"]*"|\S+)' % re.escape(key))
    return pat.sub("%s=%s" % (key, val), s) if pat.search(s) else (s + " %s=%s" % (key, val)).strip()


def camera_holder():
    """Who holds the sensor when Argus refuses: the basir-hil service or a BASIR / logger process."""
    try:
        r = subprocess.run(["systemctl", "is-active", "basir-hil"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True, timeout=2)
        if r.stdout.strip() in ("active", "activating"):
            return "basir-hil.service is %s" % r.stdout.strip()
    except Exception:
        pass
    for d in os.listdir("/proc"):
        if d.isdigit() and int(d) != os.getpid():
            try:
                comm = open("/proc/%s/comm" % d).read().strip()
            except OSError:
                continue
            if comm in ("basir", "camera_logger", "gst-launch-1.0"):
                return "process %s (pid %s)" % (comm, d)
    return ""


def sensor_modes(sid, timeout=20):
    """[(width, height, fps)] of the sensor's modes, from what nvarguscamerasrc prints when it opens."""
    try:
        r = subprocess.run(["gst-launch-1.0", "nvarguscamerasrc", "sensor-id=%d" % sid, "num-buffers=1", "!", "fakesink"],
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT, universal_newlines=True, timeout=timeout)
        text = r.stdout
    except Exception as e:  # noqa: BLE001
        text = getattr(e, "output", None) or ""
        if isinstance(text, bytes):
            text = text.decode("utf-8", "replace")
    out = []
    for w, h, fr in re.findall(r"(\d+) x (\d+) FR = ([\d.,]+) fps", text):
        out.append((int(w), int(h), float(fr.replace(",", "."))))
    return out


class Argus:
    """camstream.py's pipeline: BASIR's (src/hil_runner.cpp, run_argus), the appsink aside."""
    def __init__(s, cfg, gain, exposure_us, flight_isp):
        c = read_section(cfg, "hil_camera_serial")
        s.fps, s.flip, s.sid = int(c.get("imx_framerate", 10)), int(c.get("imx_flip_method", 0)), int(c.get("imx_sensor_id", 0))
        if "imx_width" in c and "imx_height" in c:
            s.W, s.H = int(c["imx_width"]), int(c["imx_height"])
        else:
            # no BASIR config (a new board, another sensor): the sensor's largest mode, as Argus lists it
            m = sensor_modes(s.sid)
            s.W, s.H, top = max(m, key=lambda x: x[0] * x[1]) if m else (1456, 1088, 60.0)
            s.fps = max(1, min(s.fps, int(top)))
        s.extra0, s.flight_isp = c.get("imx_argus_extra", ""), flight_isp
        s.gain, s.exposure = gain, exposure_us
        s.pipe, s.threads, s.err, s.lock, s.ran = None, [], "", threading.Lock(), False
        s.halt = threading.Event()

    def launch(s):
        extra = set_opt(s.extra0, "gainrange", '"%s"' % s.gain)
        if s.exposure:
            lo, hi = (int(float(v) * 1000) for v in s.exposure.split())
            extra = set_opt(extra, "exposuretimerange", '"%d %d"' % (lo, hi))
        if not s.flight_isp:
            extra = set_opt(extra, "tnr-mode", "0")
            extra = set_opt(extra, "ee-mode", "0")
            extra = re.sub(r"\s*\b(tnr-strength|ee-strength)=\S+", "", extra)
        return ("nvarguscamerasrc sensor-id=%d saturation=0 %s ! "
                "video/x-raw(memory:NVMM),width=%d,height=%d,framerate=%d/1,format=NV12 ! "
                "nvvidconv flip-method=%d ! video/x-raw,format=GRAY8 ! "
                "appsink name=sink drop=true max-buffers=1 sync=false" % (s.sid, extra, s.W, s.H, s.fps, s.flip))

    def start(s, timeout=8.0):
        global Gst
        try:
            if Gst is None:
                import gi
                gi.require_version("Gst", "1.0")
                gi.require_version("GstApp", "1.0")
                from gi.repository import Gst as G, GstApp  # noqa: F401
                G.init(None)
                Gst = G
            s.halt.clear()
            s.err, s.ran = "", False
            L = s.launch()
            log(L)
            s.pipe = Gst.parse_launch(L)
            s.sink = s.pipe.get_by_name("sink")
        except Exception as e:
            s.err = "%s: %s" % (type(e).__name__, e)
            return False
        seq0, s.ran = FR.seq, True
        if s.pipe.set_state(Gst.State.PLAYING) == Gst.StateChangeReturn.FAILURE:
            s.err = "set_state(PLAYING) failed"
        else:
            s.threads = [threading.Thread(target=f, daemon=True) for f in (s._grab, s._bus)]
            for t in s.threads:
                t.start()
            t_end = time.time() + timeout
            while FR.seq == seq0 and not s.err and not STOP.is_set() and time.time() < t_end:
                time.sleep(0.05)
            if FR.seq == seq0 and not s.err:
                s.err = "no frame within %.0f s" % timeout
        if FR.seq == seq0:
            s.stop()
            return False
        return True

    def failure(s):
        if not s.ran:                                 # no gi, or the pipeline did not parse
            return "pipeline_failed", s.err
        time.sleep(0.2)                               # let the plugin's own printout arrive
        holder = camera_holder()
        text = s.err + " " + "".join(TAIL[-20:])
        busy = holder or re.search(r"CaptureSession|busy|in use", text, re.I)
        return ("camera_busy" if busy else "pipeline_failed"), ("%s; %s" % (holder, s.err) if holder else s.err)

    def _grab(s):
        while not s.halt.is_set():
            smp = s.sink.emit("try-pull-sample", 200 * Gst.MSECOND)
            if smp is None:
                continue
            buf = smp.get_buffer()
            ok, mi = buf.map(Gst.MapFlags.READ)
            if not ok:
                continue
            try:
                a = np.frombuffer(mi.data, np.uint8)
                if a.size != s.W * s.H:                   # padded rows: keep W bytes of each
                    a = a[:a.size // s.H * s.H].reshape(s.H, -1)[:, :s.W]
                img = a.reshape(s.H, s.W).copy()
            finally:
                buf.unmap(mi)
            FR.put(img)

    def _bus(s):
        pipe = s.pipe
        bus = pipe.get_bus()
        while not s.halt.is_set():
            m = bus.timed_pop_filtered(200 * Gst.MSECOND, Gst.MessageType.ERROR | Gst.MessageType.EOS)
            if m is None:
                continue
            if m.type == Gst.MessageType.ERROR:
                e, dbg = m.parse_error()
                s.err = "%s | %s" % (e.message, dbg)
            else:
                s.err = "EOS"
            log("pipeline stopped:", s.err)
            st.error = "pipeline: " + s.err
            s.halt.set()
            pipe.set_state(Gst.State.NULL)            # give the sensor back now, not at exit

    def stop(s):
        s.halt.set()
        for t in s.threads:
            if t is not threading.current_thread():
                t.join(1.0)
        s.threads = []
        if s.pipe is not None:
            s.pipe.set_state(Gst.State.NULL)          # hands the sensor back to Argus cleanly
            s.pipe = None


class Fake:
    """fake_board.py: the 5x7 board on A4 through a known camera (pinhole + 5-coefficient distortion, blur,
    noise) in a scripted run of poses, each held still for a while after a shaky arrival."""
    W, H = 1456, 1088
    PX, SQ = 10.0, 28.5                               # texture px per mm, square mm

    def __init__(s, hold):
        s.hold, s.halt, s.err = hold, threading.Event(), ""
        s.K = np.array([[955.0, 0, 712.3], [0, 951.0, 561.8], [0, 0, 1]])
        s.D = np.array([0.07, -0.14, -0.003, 0.0004, 0.09])
        PX, sq = s.PX, s.SQ
        s.tex = np.full((int(297 * PX), int(210 * PX)), 235, np.uint8)
        s.x0, s.y0 = (210 - 6 * sq) / 2, (297 - 8 * sq) / 2
        for r in range(8):
            for c in range(6):
                if (r + c) % 2 == 1:
                    s.tex[int((s.y0 + r * sq) * PX):int((s.y0 + (r + 1) * sq) * PX),
                          int((s.x0 + c * sq) * PX):int((s.x0 + (c + 1) * sq) * PX)] = 25
        s.rng = np.random.default_rng(3)
        s.poses = []
        for u, v in [(0.5, 0.5), (0.25, 0.3), (0.75, 0.3), (0.25, 0.7), (0.75, 0.7), (0.5, 0.3), (0.5, 0.7),
                     (0.22, 0.5), (0.78, 0.5)]:
            for ax, ay in [(0, 0), (30, 0), (-30, 0), (0, 35), (0, -35)]:
                az = (90.0 if s.rng.random() < 0.4 else 0.0) + s.rng.normal(0, 6)
                s.poses.append((u, v, 0.40 + 0.12 * s.rng.random(), ax + s.rng.normal(0, 4), ay + s.rng.normal(0, 4), az))

    def truth(s):
        return {"K": s.K.tolist(), "D": s.D.tolist()}

    def start(s, timeout=None):
        W, H, K, D = s.W, s.H, s.K, s.D
        u, v = np.meshgrid(np.arange(W, dtype=np.float64), np.arange(H, dtype=np.float64))
        if cv2 is not None:                           # for every pixel of the distorted image, its normalised ray
            g = np.stack([u, v], -1).reshape(-1, 1, 2).astype(np.float32)
            crit = (cv2.TERM_CRITERIA_COUNT | cv2.TERM_CRITERIA_EPS, 40, 1e-9)
            und = (cv2.undistortPointsIter(g, K, D, None, None, crit) if hasattr(cv2, "undistortPointsIter")
                   else cv2.undistortPoints(g, K, D, None, None, crit))       # OpenCV >= 4.11 merged the two
            und = und.reshape(H, W, 2).astype(np.float64)
            s.ux, s.uy = und[..., 0], und[..., 1]
        else:                                         # OpenCV's iteration, in numpy
            k1, k2, p1, p2, k3 = D
            x0, y0 = (u - K[0, 2]) / K[0, 0], (v - K[1, 2]) / K[1, 1]
            x, y = x0.copy(), y0.copy()
            for _ in range(20):
                r2 = x * x + y * y
                icd = 1.0 / (1 + ((k3 * r2 + k2) * r2 + k1) * r2)
                x, y = (x0 - (2 * p1 * x * y + p2 * (r2 + 2 * x * x))) * icd, (y0 - (p1 * (r2 + 2 * y * y) + 2 * p2 * x * y)) * icd
            s.ux, s.uy = x, y
        threading.Thread(target=s._run, daemon=True).start()
        return FR.wait(0, 10.0)[0] is not None

    def render(s, R, t):
        # board point (X, Y, 0) in metres, origin at the first inner corner; texture px = (x0+sq + 1000X) * PX
        Hi = np.linalg.inv(np.column_stack([R[:, 0], R[:, 1], t]))
        x, y = s.ux, s.uy
        den = Hi[2, 0] * x + Hi[2, 1] * y + Hi[2, 2]
        mx = ((s.x0 + s.SQ) + (Hi[0, 0] * x + Hi[0, 1] * y + Hi[0, 2]) / den * 1000.0) * s.PX - 0.5
        my = ((s.y0 + s.SQ) + (Hi[1, 0] * x + Hi[1, 1] * y + Hi[1, 2]) / den * 1000.0) * s.PX - 0.5
        if cv2 is not None:
            img = cv2.remap(s.tex, mx.astype(np.float32), my.astype(np.float32), cv2.INTER_LINEAR,
                            borderMode=cv2.BORDER_CONSTANT, borderValue=90)
            img = cv2.GaussianBlur(img, (0, 0), 1.6).astype(np.float32)
        else:
            h, w = s.tex.shape
            p = np.pad(s.tex.astype(np.float32), 1, constant_values=90.0)
            fx0, fy0 = np.floor(mx), np.floor(my)
            ax, ay = (mx - fx0).astype(np.float32), (my - fy0).astype(np.float32)
            xi, yi = np.clip(fx0.astype(np.int64) + 1, 0, w), np.clip(fy0.astype(np.int64) + 1, 0, h)
            img = ((p[yi, xi] * (1 - ax) + p[yi, xi + 1] * ax) * (1 - ay)
                   + (p[yi + 1, xi] * (1 - ax) + p[yi + 1, xi + 1] * ax) * ay)
            img[(mx < -1) | (my < -1) | (mx > w) | (my > h)] = 90.0
            img = blur_np(img, 1.6)
        noise = np.random.default_rng().normal(0, 2.0, img.shape)
        return np.clip(img + noise, 0, 255).astype(np.uint8)

    def pose(s, u, v, dist, ax, ay, az):
        """board centre at image fraction (u, v), distance dist, tilted ax about x, ay about y, rolled az."""
        def rot(i, deg):
            c, n = math.cos(math.radians(deg)), math.sin(math.radians(deg))
            j, k = (i + 1) % 3, (i + 2) % 3
            R = np.eye(3)
            R[j, j], R[j, k], R[k, j], R[k, k] = c, -n, n, c
            return R
        R = rot(0, ax) @ rot(1, ay) @ rot(2, az)
        K = s.K
        ray = np.array([(u * s.W - K[0, 2]) / K[0, 0], (v * s.H - K[1, 2]) / K[1, 1], 1.0])
        mid = np.array([2 * s.SQ / 1000.0, 3 * s.SQ / 1000.0, 0.0])   # centre of the inner-corner grid
        return R, ray / np.linalg.norm(ray) * dist - R @ mid

    def _run(s):
        i, rng, t_next = 0, s.rng, time.time()
        while not s.halt.is_set():
            u, v, d, ax, ay, az = s.poses[i % len(s.poses)]
            i += 1
            t_end, k = time.time() + s.hold, 0
            while time.time() < t_end and not s.halt.is_set():
                j = max(0.0, 1.0 - k / 4.0)                    # shaky for the first frames
                R, t = s.pose(u + rng.normal(0, 0.01) * j, v + rng.normal(0, 0.01) * j, d, ax, ay, az)
                FR.put(s.render(R, t))
                k += 1
                t_next = max(t_next + 0.1, time.time() - 0.1)  # 10 fps, as the camera
                time.sleep(max(0.0, t_next - time.time()))

    def stop(s):
        s.halt.set()

    def failure(s):
        return "pipeline_failed", s.err or "fake camera produced no frame"


# ---------------------------------------------------------------- focus
def rois(W, H):
    s, cs = 288, 320
    ix, iy = int(0.04 * W), int(0.04 * H)
    return [("centre", (W // 2 - cs // 2, H // 2 - cs // 2, cs, cs)), ("tl", (ix, iy, s, s)), ("tr", (W - ix - s, iy, s, s)),
            ("bl", (ix, H - iy - s, s, s)), ("br", (W - ix - s, H - iy - s, s, s))]


G3 = None


def sharpness(roi):
    global G3
    if cv2 is not None:
        f = cv2.GaussianBlur(roi.astype(np.float32), (3, 3), 0.7)
        gx = cv2.Sobel(f, cv2.CV_32F, 1, 0, ksize=3)
        gy = cv2.Sobel(f, cv2.CV_32F, 0, 1, ksize=3)
    else:                                             # the same filters in numpy
        if G3 is None:
            G3 = _gauss_k(0.7, 1).astype(np.float32)
        f = _sep3(roi.astype(np.float32), G3, G3)
        gx, gy = _sep3(f, (1, 2, 1), (-1, 0, 1)), _sep3(f, (-1, 0, 1), (1, 2, 1))
    mu = float(f.mean())
    return float(np.mean(gx * gx + gy * gy)) / (mu * mu + 25.0) * 100.0


def focus_metrics(img):
    regs, tot = [], 0.0
    vals = [(k, r, sharpness(img[r[1]:r[1] + r[3], r[0]:r[0] + r[2]])) for k, r in rois(img.shape[1], img.shape[0])]
    hist = np.bincount(img[::4, ::4].ravel(), minlength=256)
    cs = np.cumsum(hist)
    with st.lock:
        for k, r, v in vals:
            e = st.ema.get(k)
            e = v if e is None else 0.5 * e + 0.5 * v
            st.ema[k] = e
            st.peak[k] = max(st.peak.get(k, 0.0), e)
            tot += e
            regs.append({"name": k, "rect": list(r), "score": e, "peak": st.peak[k],
                         "pct": 100.0 * e / st.peak[k] if st.peak[k] > 0 else 0.0})
        ov = tot / len(regs)
        st.peak["overall"] = max(st.peak.get("overall", 0.0), ov)
        st.focus = {"regions": regs, "overall": ov, "peak": st.peak["overall"]}
        st.bright = {"mean": float((hist * np.arange(256)).sum() / cs[-1]),
                     "p99": int(np.searchsorted(cs, 0.99 * cs[-1])),
                     "saturated_pct": float(hist[250:].sum() * 100.0 / cs[-1])}


# ---------------------------------------------------------------- chessboard
def order(c):
    """Corners row by row in one fixed handedness, and of the board's two 180-degree-symmetric orderings the
    one whose long axis points down (portrait) or right (landscape) in the image."""
    g = c.reshape(a.rows, a.cols, 2)
    u, v = g[0, -1] - g[0, 0], g[-1, 0] - g[0, 0]
    if u[0] * v[1] - u[1] * v[0] < 0:          # mirrored: reverse every row
        g = g[:, ::-1]
        v = g[-1, 0] - g[0, 0]
    flip = (v[1] < 0) if abs(v[1]) >= abs(v[0]) else (v[0] < 0)
    c = g.reshape(-1, 2)
    if flip:
        c = c[::-1]
    return np.ascontiguousarray(c, np.float32)


def grid_step(c):
    g = c.reshape(a.rows, a.cols, 2)
    d1 = np.linalg.norm(np.diff(g, axis=1), axis=2)
    d2 = np.linalg.norm(np.diff(g, axis=0), axis=2)
    return float(min(np.median(d1), np.median(d2)))


def stretch(img):
    """Linear contrast stretch (0.5-99.5 percentiles to 0-255): a hazy, low-contrast picture defeats the
    detectors' quick checks; a linear map of the grey levels moves no corner."""
    lo, hi = np.percentile(img[::4, ::4], (0.5, 99.5))
    k = 255.0 / max(float(hi - lo), 1.0)
    return cv2.convertScaleAbs(img, alpha=k, beta=-float(lo) * k)


def detect(img):
    """Found on the half-size frame (quick check, then the full search), refined on the full-resolution one."""
    small = stretch(cv2.resize(img, (img.shape[1] // 2, img.shape[0] // 2), interpolation=cv2.INTER_AREA))
    flags = cv2.CALIB_CB_ADAPTIVE_THRESH | cv2.CALIB_CB_NORMALIZE_IMAGE
    ok, c = cv2.findChessboardCorners(small, PAT, flags=flags | cv2.CALIB_CB_FAST_CHECK)
    if not ok:                                  # the quick check misses many hazy frames
        ok, c = cv2.findChessboardCorners(small, PAT, flags=flags)
    if not ok:
        return None
    c = c.reshape(-1, 2) * 2.0 + 0.5
    w = int(np.clip(grid_step(c) * 0.3, 4, 15))
    c = cv2.cornerSubPix(img, c.reshape(-1, 1, 2).astype(np.float32), (w, w), (-1, -1),
                         (cv2.TERM_CRITERIA_EPS + cv2.TERM_CRITERIA_MAX_ITER, 40, 0.01)).reshape(-1, 2)
    return order(c)


def K_guess(W, H):
    return np.array([[952.0 * W / 1456, 0, W / 2.0], [0, 948.0 * W / 1456, H / 2.0], [0, 0, 1]])


def pose_of(c, W, H):
    ok, rv, tv = cv2.solvePnP(OBJ, c.reshape(-1, 1, 2), K_guess(W, H), None, flags=cv2.SOLVEPNP_IPPE)
    if not ok:
        return None
    n = cv2.Rodrigues(rv)[0][:, 2]
    return {"center": c.mean(0), "normal": n, "dist": float(np.linalg.norm(tv)),
            "tilt": float(np.degrees(np.arccos(min(1.0, abs(n[2]))))), "tilt_dir": [float(n[0]), float(n[1])]}


def is_novel(p, W, H):
    diag = float(np.hypot(W, H))
    for v in st.views:
        same_place = np.linalg.norm(p["center"] - v["center"]) < 0.06 * diag
        ang = np.degrees(np.arccos(np.clip(abs(float(np.dot(p["normal"], v["normal"]))), -1, 1)))
        same_dist = abs(np.log(p["dist"] / v["dist"])) < 0.15
        if same_place and ang < 8.0 and same_dist:
            return False
    return True


def add_coverage(c):
    if st.cov is None:
        st.cov = np.zeros((st.H // 4, st.W // 4), np.uint16)
    m = np.zeros(st.cov.shape, np.uint8)
    cv2.fillConvexPoly(m, cv2.convexHull((c / 4.0).astype(np.int32)), 1)
    st.cov += m


def new_session(path=None):
    st.session = path or os.path.join(SESSION_ROOT, time.strftime("%Y%m%d_%H%M%S"))
    while path is None and os.path.exists(st.session):
        st.session += "_"
    st.views, st.next_idx, st.cov, st.last_view = [], 1, None, None
    st.solve = {"state": "idle"}


def load_views():
    for f in sorted(glob.glob(os.path.join(st.session, "views", "v_*.json"))):
        j = json.load(open(f))
        c = np.array(j.get("corners_sb") or j["corners_subpix"], np.float32)
        st.W, st.H = j["size"]
        p = pose_of(c, st.W, st.H)
        if p is None:
            continue
        p.update(name=j["name"], corners=c, sb=j.get("corners_sb") is not None)
        st.views.append(p)
        add_coverage(c)
        st.next_idx = max(st.next_idx, int(j["name"][2:]) + 1)


def capture(img, det, p, manual, session):
    try:
        ok, sb = cv2.findChessboardCornersSB(stretch(img), PAT, flags=cv2.CALIB_CB_EXHAUSTIVE
                                             | cv2.CALIB_CB_ACCURACY | cv2.CALIB_CB_NORMALIZE_IMAGE)
        sbc, agree = None, None
        if ok:
            sbc = order(sb.reshape(-1, 2))
            agree = float(np.median(np.linalg.norm(sbc - det, axis=1)))
            if agree > 1.5:                      # not the same corners: keep only the sub-pixel ones
                sbc = None
        views = os.path.join(session, "views")
        os.makedirs(views, exist_ok=True)
        with st.lock:
            name = "v_%03d" % st.next_idx
            st.next_idx += 1
        cv2.imwrite(os.path.join(views, name + ".png"), img)
        j = {"name": name, "size": [int(img.shape[1]), int(img.shape[0])], "pattern": list(PAT),
             "square_mm": a.square_mm, "time": time.time(), "manual": manual,
             "corners_subpix": det.tolist(), "corners_sb": None if sbc is None else sbc.tolist(),
             "sb_vs_subpix_px": agree, "tilt_deg": p["tilt"], "dist_m": p["dist"]}
        with open(os.path.join(views, name + ".json"), "w") as f:
            json.dump(j, f)
        with st.lock:
            if st.session == session:
                st.views.append(dict(p, name=name, corners=det, sb=sbc is not None))
                add_coverage(det)
                st.last_view = {"name": name, "tilt": p["tilt"], "dist": p["dist"], "sb": sbc is not None,
                                "manual": manual, "time": time.time()}
    except Exception as e:
        st.last_view = {"error": "%s: %s" % (type(e).__name__, e), "time": time.time()}
    finally:
        st.capturing = False


def delete_last():
    with st.lock:
        if not st.views:
            return None
        v = st.views.pop()
        for ext in (".png", ".json"):
            try:
                os.remove(os.path.join(st.session, "views", v["name"] + ext))
            except OSError:
                pass
        st.cov = None
        for w in st.views:
            add_coverage(w["corners"])
        return v["name"]


# ---------------------------------------------------------------- guidance
ZONES = {"tl": (0, 0), "tr": (1, 0), "bl": (0, 1), "br": (1, 1)}


def coverage_summary():
    """camcal_ui's coverage and tips, the tips as codes. Call with st.lock held."""
    W, H = st.W, st.H
    cells = np.zeros((3, 4), int)                      # rows x cols of the image, views with >= 3 corners
    zones = {k: 0 for k in ZONES}
    tilts = [0, 0, 0, 0, 0]
    dirs = {"left": 0, "right": 0, "up": 0, "down": 0}
    for v in st.views:
        c = v["corners"]
        cx = np.clip((c[:, 0] / W * 4).astype(int), 0, 3)
        cy = np.clip((c[:, 1] / H * 3).astype(int), 0, 2)
        cnt = np.zeros((3, 4), int)
        np.add.at(cnt, (cy, cx), 1)
        cells += cnt >= 3
        for k, (zx, zy) in ZONES.items():
            x_ok = c[:, 0] < 0.2 * W if zx == 0 else c[:, 0] > 0.8 * W
            y_ok = c[:, 1] < 0.2 * H if zy == 0 else c[:, 1] > 0.8 * H
            if np.any(x_ok & y_ok):
                zones[k] += 1
        t = v["tilt"]
        tilts[0 if t < 10 else 1 if t < 20 else 2 if t < 30 else 3 if t < 45 else 4] += 1
        if t >= 15:
            nx, ny = v["normal"][0], v["normal"][1]
            if abs(nx) >= abs(ny):
                dirs["right" if nx > 0 else "left"] += 1
            else:
                dirs["down" if ny > 0 else "up"] += 1
    tips = []
    miss = [k for k, z in zones.items() if z < 2]
    if miss:
        tips.append("fill_corners")
    lacking = []
    if sum(tilts[2:]) < 8:
        tips.append("tilt_more")
    else:
        lacking = [k for k, x in dirs.items() if x < 2]
        if lacking:
            tips.append("tilt_dirs")
    if int((cells == 0).sum()):
        tips.append("fill_edges")
    if len(st.views) < VIEW_TARGET:
        tips.append("more_views")
    if not tips:
        tips.append("enough_views")
    cov = {"cols": 4, "rows": 3, "grid": cells.tolist(), "zones": zones, "corners_missing": miss, "tilts": tilts,
           "tilt_bins_deg": [10, 20, 30, 45], "dirs": dirs, "tilt_missing": lacking,
           "covered_pct": 0.0 if st.cov is None else float((st.cov > 0).mean() * 100.0)}
    return cov, tips


def live_tips():
    t = []
    b = st.bright
    if b and b["p99"] < 60:
        t.append("too_dark")
    if b and b["saturated_pct"] > 2.0:
        t.append("too_bright")
    if st.mode != "calib":
        return t
    if cv2 is None:
        return t + ["opencv_missing"]
    if st.det is None:
        t.append("board_not_found")
    elif st.board_frac < 0.025:
        t.append("move_closer")
    elif st.still < STILL_FRAMES:
        t.append("hold_still")
    elif not st.novel:
        t.append("change_pose")
    return t


# ---------------------------------------------------------------- processing
def process_loop():
    last, prev, misses = 0, None, 0
    while not STOP.is_set():
        img, seq = FR.wait(last, 0.5)
        if img is None or seq == last:
            continue
        last = seq
        try:
            t0 = time.perf_counter()
            st.H, st.W = img.shape
            focus_metrics(img)
            t1 = time.perf_counter()
            st.t_focus = 0.9 * st.t_focus + 0.1 * (t1 - t0) * 1e3 if st.t_focus else (t1 - t0) * 1e3
            if st.mode == "calib" and cv2 is not None:
                det = detect(img)
                if det is not None:
                    if prev is not None:
                        d = np.linalg.norm(det - prev, axis=1)
                        st.motion = float(np.median(d))
                        st.still = st.still + 1 if (st.motion < STILL_MED_PX and float(d.max()) < STILL_MAX_PX) else 0
                    prev, misses = det, 0
                    st.last_seen = (time.time(), img, det)
                else:                           # one missed frame keeps the count; two start again
                    misses += 1
                    if misses >= 2:
                        prev, st.motion, st.still = None, None, 0
                p = pose_of(det, st.W, st.H) if det is not None else None
                with st.lock:
                    st.det, st.pose = det, p
                    st.novel = p is not None and is_novel(p, st.W, st.H)
                    st.board_frac = 0.0 if det is None else float(cv2.contourArea(cv2.convexHull(det)) / (st.W * st.H))
                if st.auto and p is not None and st.novel and st.still >= STILL_FRAMES and not st.capturing:
                    st.capturing = True
                    threading.Thread(target=capture, args=(img.copy(), det.copy(), p, False, st.session), daemon=True).start()
                dt = (time.perf_counter() - t1) * 1e3
                st.t_detect = 0.9 * st.t_detect + 0.1 * dt if st.t_detect else dt
            else:
                prev, misses = None, 0
                with st.lock:
                    st.det, st.pose, st.still, st.motion, st.novel = None, None, 0, None, False
        except Exception as e:
            st.error = "processing: %s: %s" % (type(e).__name__, e)
            log(st.error)
            time.sleep(0.2)


# ---------------------------------------------------------------- solve (camcal_solve.py)
class SolveError(Exception):
    pass


def solve_session(session, cols, rows, square_mm, halves=40, try_ro=True, progress=lambda s: None):
    """OpenCV's 5-coefficient model (k1 k2 p1 p2 k3), the model BASIR's ground-speed and classical stages take.
      1. plain calibration (calibrateCameraExtended); views whose error is far above the rest are dropped once;
      2. the spread of the result over random halves of the views: an honest error bar (OpenCV's sigma assumes
         independent pixel noise and is optimistic);
      3. object-releasing calibration (calibrateCameraROExtended): the board's shape is estimated as well,
         which takes out a paper that is not flat, and says how far from flat it was; it is chosen when it cuts
         the RMS by more than 15 % or the board is more than 0.3 mm off flat.
    Writes calib_result.json and config_snippet.cfg into the session directory and returns the result."""
    files = sorted(glob.glob(os.path.join(session, "views", "v_*.json")))
    if len(files) < 8:
        raise SolveError("too_few_views: only %d views, take at least %d" % (len(files), VIEW_TARGET))
    obj = np.zeros((cols * rows, 3), np.float32)
    obj[:, :2] = np.mgrid[0:cols, 0:rows].T.reshape(-1, 2) * (square_mm / 1000.0)
    names, pts, n_sb, W, H = [], [], 0, None, None
    for f in files:
        j = json.load(open(f))
        c = j.get("corners_sb")
        n_sb += c is not None
        if c is None:
            c = j["corners_subpix"]
        names.append(j["name"])
        pts.append(np.array(c, np.float32).reshape(-1, 1, 2))
        W, H = j["size"]
    OBJS = [obj.reshape(-1, 1, 3)] * len(pts)
    CRIT = (cv2.TERM_CRITERIA_COUNT + cv2.TERM_CRITERIA_EPS, 300, 1e-12)

    def calib(idx):
        rms, K, D, rv, tv, sdi, _, pve = cv2.calibrateCameraExtended(
            [OBJS[i] for i in idx], [pts[i] for i in idx], (W, H), None, None, flags=0, criteria=CRIT)
        return dict(rms=rms, K=K, D=D.ravel()[:5], sd=sdi.ravel(), pve=pve.ravel(), rv=rv, tv=tv, idx=list(idx))

    def kparams(K):
        return dict(fx=float(K[0, 0]), fy=float(K[1, 1]), cx=float(K[0, 2]), cy=float(K[1, 2]))

    progress("plain")
    idx = list(range(len(pts)))
    r = calib(idx)
    med = float(np.median(r["pve"]))
    bad = [i for i, e in zip(r["idx"], r["pve"]) if e > max(3.0 * med, med + 0.3)]
    if bad and len(idx) - len(bad) >= 12:
        idx = [i for i in idx if i not in bad]
        r = calib(idx)

    tilts, dists = [], []
    for rv, tv in zip(r["rv"], r["tv"]):
        n = cv2.Rodrigues(rv)[0][:, 2]
        tilts.append(math.degrees(math.acos(min(1.0, abs(n[2])))))
        dists.append(float(np.linalg.norm(tv)))
    cover = np.zeros((3, 4), int)
    for i in idx:
        c = pts[i].reshape(-1, 2)
        cnt = np.zeros((3, 4), int)
        np.add.at(cnt, (np.clip((c[:, 1] / H * 3).astype(int), 0, 2), np.clip((c[:, 0] / W * 4).astype(int), 0, 3)), 1)
        cover += cnt >= 3

    rng = np.random.default_rng(1)
    half = []
    for h in range(halves):
        progress("halves %d/%d" % (h + 1, halves))
        sel = sorted(rng.choice(idx, size=len(idx) // 2, replace=False).tolist())
        try:
            half.append(kparams(calib(sel)["K"]))
        except cv2.error:
            pass
    spread = {k: float(np.std([h[k] for h in half]) / math.sqrt(2.0)) for k in ("fx", "fy", "cx", "cy")} if half else {}

    ro, ro_err = None, None
    if try_ro:
        progress("ro")
        try:
            out = cv2.calibrateCameraROExtended(
                [OBJS[i] for i in idx], [pts[i] for i in idx], (W, H), cols - 1, r["K"].copy(),
                r["D"].reshape(1, -1).copy(), flags=cv2.CALIB_USE_INTRINSIC_GUESS, criteria=CRIT)
            rms_ro, K_ro, D_ro, rv_ro, tv_ro, newobj = out[:6]
            P = newobj.reshape(-1, 3).astype(np.float64)
            Pc = P - P.mean(0)
            dev = Pc @ np.linalg.svd(Pc)[2][2] * 1000.0      # mm off the best plane
            ro = dict(rms=float(rms_ro), K=K_ro, D=D_ro.ravel()[:5], sd=out[6].ravel(), pve=out[9].ravel(), idx=list(idx),
                      flat_max_mm=float(np.abs(dev).max()), flat_rms_mm=float(np.sqrt(np.mean(dev ** 2))),
                      dev_grid=dev.reshape(rows, cols).round(2).tolist())
        except cv2.error as e:
            ro_err = str(e)
            log("object-releasing calibration failed:", e)

    # the object-releasing one when the board's shape explains a real part of the error (far more than its ~3
    # extra numbers per corner could by chance) or the paper was measurably not flat
    use = "ro" if ro is not None and (ro["rms"] < 0.85 * r["rms"] or ro["flat_max_mm"] > 0.3) else "plain"
    sel = ro if use == "ro" else r
    Kp = kparams(sel["K"])
    D = [float(x) for x in sel["D"]]
    fovx = 2 * math.degrees(math.atan(W / (2 * Kp["fx"])))
    fovy = 2 * math.degrees(math.atan(H / (2 * Kp["fy"])))

    def line(k, v):
        return "%-17s = %s" % (k, v)
    dist_s = ", ".join("%.6f" % x for x in D)
    snip = "\n".join([
        "# camera calibration %s (%d views, RMS %.3f px); lens principal point, no mount offset yet"
        % (os.path.basename(os.path.abspath(session)), len(idx), sel["rms"]),
        "[map]", line("lens_fov_x", "%.2f" % fovx), line("lens_fov_y", "%.2f" % fovy),
        line("lens_cx", "%.1f" % Kp["cx"]), line("lens_cy", "%.1f" % Kp["cy"]),
        "[ground_speed]", line("fx", "%.2f" % Kp["fx"]), line("fy", "%.2f" % Kp["fy"]),
        line("cx", "%.2f" % Kp["cx"]), line("cy", "%.2f" % Kp["cy"]), line("dist", dist_s),
        "[classical]", line("fx", "%.2f" % Kp["fx"]), line("fy", "%.2f" % Kp["fy"]),
        line("cx", "%.2f" % Kp["cx"]), line("cy", "%.2f" % Kp["cy"]), line("dist", dist_s),
        line("image_w", str(W)), line("image_h", str(H)), ""])
    with open(os.path.join(session, "config_snippet.cfg"), "w") as f:
        f.write(snip)

    def js(d):
        o = {k: (v.tolist() if isinstance(v, np.ndarray) else v) for k, v in d.items() if k not in ("rv", "tv")}
        o.update(kparams(d["K"]), dist=[float(x) for x in d["D"]])
        return o
    res = {"used": use, "chosen": dict(Kp, dist=D, fov_x=fovx, fov_y=fovy, rms=float(sel["rms"])),
           "plain": js(r), "ro": None if ro is None else js(ro), "ro_error": ro_err,
           "flatness_mm": None if ro is None else ro["flat_max_mm"], "halves_sigma": spread,
           "views_used": [names[i] for i in idx], "views_dropped": [names[i] for i in range(len(pts)) if i not in idx],
           "per_view_rms": [float(x) for x in sel["pve"]], "views_with_sb_corners": n_sb,
           "tilts": tilts, "dists": dists, "cover": cover.tolist(), "image_size": [W, H],
           "board": {"cols": cols, "rows": rows, "square_mm": square_mm},
           "session": os.path.abspath(session), "created": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "config_snippet": snip}
    with open(os.path.join(session, "calib_result.json"), "w") as f:
        json.dump(res, f, indent=1)
    return res


def run_solve(session):
    def prog(s):
        st.solve["progress"] = s
    try:
        r = solve_session(session, a.cols, a.rows, a.square_mm, progress=prog)
        c = r["chosen"]
        st.solve = {"state": "done", "summary": {k: c[k] for k in ("fx", "fy", "cx", "cy", "rms", "fov_x", "fov_y")},
                    "used": r["used"], "views_used": len(r["views_used"]), "halves_sigma": r["halves_sigma"]}
    except Exception as e:
        st.solve = {"state": "failed", "error": str(e) if isinstance(e, SolveError) else "%s: %s" % (type(e).__name__, e)}


# ---------------------------------------------------------------- web
def state_json():
    with st.lock:
        cov, tips = coverage_summary()
        det = st.det
        s = {"seq": FR.seq, "fps": round(FR.fps, 2), "size": [st.W, st.H], "opencv": cv2 is not None,
             "opencv_error": CV_ERR or None, "fake": CAM.truth() if isinstance(CAM, Fake) else None,
             "mode": st.mode, "error": st.error or None, "focus": st.focus,
             "detect": {"found": det is not None, "corners": [] if det is None else det.round(2).tolist(),
                        "still": st.still >= STILL_FRAMES, "still_frames": st.still, "motion": st.motion,
                        "novel": bool(st.novel), "board_frac": st.board_frac, "capturing": st.capturing,
                        "pattern": [a.cols, a.rows]},
             "views": {"count": len(st.views), "target": VIEW_TARGET, "auto": st.auto, "last": st.last_view,
                       "list": [{"name": v["name"], "tilt": round(v["tilt"], 1), "dist": round(v["dist"], 3), "sb": v["sb"]}
                                for v in st.views]},
             "coverage": cov, "tips": live_tips() + (tips if st.mode == "calib" and cv2 is not None else []),
             "brightness": st.bright, "solve": dict(st.solve), "session": st.session,
             "timing": {"focus_ms": round(st.t_focus, 2), "detect_ms": round(st.t_detect, 2)}}
    return s


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _send(self, body, ctype="application/json", code=200, headers=()):
        if not isinstance(body, bytes):
            body = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        for k, v in headers:
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def _image(self, img, q, headers=()):
        body, ctype = encode(img, q)
        self._send(body, ctype, headers=(("X-Seq", str(FR.seq)),) + tuple(headers))

    def do_GET(self):
        u = urlparse(self.path)
        q = {k: v[0] for k, v in parse_qs(u.query).items()}
        img = FR.img
        try:
            if u.path == "/state":
                self._send(state_json())
            elif u.path in ("/preview.jpg", "/crop.jpg") and img is None:
                self._send({"error": "no_frame"}, code=503)
            elif u.path == "/preview.jpg":
                H, W = img.shape
                w = int(min(max(int(q.get("w", 960)), 64), W))
                self._image(resize(img, w, max(1, round(H * w / W))), int(q.get("q", 80)))
            elif u.path == "/crop.jpg":
                H, W = img.shape
                n = int(min(max(int(q.get("size", 400)), 16), W, H))
                x0 = int(min(max(round(float(q.get("x", W / 2)) - n / 2), 0), W - n))
                y0 = int(min(max(round(float(q.get("y", H / 2)) - n / 2), 0), H - n))
                self._image(img[y0:y0 + n, x0:x0 + n], int(q.get("q", 90)), (("X-Crop", "%d,%d,%d,%d" % (x0, y0, n, n)),))
            elif u.path == "/coverage.png":
                with st.lock:
                    m = np.zeros((st.H // 4, st.W // 4), np.uint8) if st.cov is None else ((st.cov > 0) * 255).astype(np.uint8)
                self._send(png_gray(m), "image/png")
            elif u.path == "/result":
                p = os.path.join(st.session, "calib_result.json")
                if os.path.exists(p):
                    self._send(open(p, "rb").read())
                else:
                    self._send({"error": "no_result"}, code=404)
            else:
                self._send({"error": "not_found"}, code=404)
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as e:
            self._send({"error": "%s: %s" % (type(e).__name__, e)}, code=500)

    def do_POST(self):
        u = urlparse(self.path)
        try:
            n = int(self.headers.get("Content-Length") or 0)
            body = json.loads(self.rfile.read(n) or b"{}") if n else {}
            body.update({k: v[0] for k, v in parse_qs(u.query).items()})
            self._send(*self.post(u.path, body))
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as e:
            self._send({"ok": False, "error": "%s: %s" % (type(e).__name__, e)}, code=400)

    def post(self, path, b):
        if path == "/mode":
            if b.get("mode") not in ("focus", "calib"):
                return {"ok": False, "error": "bad_mode"}, "application/json", 400
            st.mode = b["mode"]
        elif path == "/auto":
            on = b.get("on")
            st.auto = on in (True, 1, "1", "true", "on")
        elif path == "/focus_reset":
            with st.lock:
                st.peak.clear()
                st.ema.clear()
        elif path == "/capture":
            if cv2 is None:
                return {"ok": False, "reason": "no_opencv"}, "application/json", 409
            t_seen, img, det = st.last_seen
            if st.mode != "calib":
                return {"ok": False, "reason": "not_calib_mode"}, "application/json", 409
            if st.capturing:
                return {"ok": False, "reason": "busy"}, "application/json", 409
            if det is None or time.time() - t_seen > 1.0:
                return {"ok": False, "reason": "not_found"}, "application/json", 409
            if st.still < 1:
                return {"ok": False, "reason": "not_still"}, "application/json", 409
            p = pose_of(det, img.shape[1], img.shape[0])
            if p is None:
                return {"ok": False, "reason": "not_found"}, "application/json", 409
            st.capturing = True
            threading.Thread(target=capture, args=(img.copy(), det.copy(), p, True, st.session), daemon=True).start()
        elif path == "/undo":
            name = delete_last()
            return {"ok": name is not None, "deleted": name}, "application/json", 200
        elif path == "/reset":
            with st.lock:
                new_session()
            return {"ok": True, "session": st.session}, "application/json", 200
        elif path == "/solve":
            if cv2 is None:
                return {"ok": False, "reason": "no_opencv"}, "application/json", 409
            with st.lock:
                if st.solve.get("state") == "running":
                    return {"ok": False, "reason": "running"}, "application/json", 409
                st.solve = {"state": "running", "progress": "start"}
            threading.Thread(target=run_solve, args=(st.session,), daemon=True).start()
        elif path == "/isp":
            if not isinstance(CAM, Argus):
                return {"ok": True, "ignored": True}, "application/json", 200
            num2 = r"\s*\d+(\.\d+)?\s+\d+(\.\d+)?\s*"
            g, e = b.get("gain", CAM.gain), b.get("exposure_us", CAM.exposure)
            if not re.fullmatch(num2, str(g)) or (e and not re.fullmatch(num2, str(e))):
                return {"ok": False, "error": "bad_values"}, "application/json", 400
            with CAM.lock:
                CAM.stop()
                CAM.gain, CAM.exposure = str(g).strip(), (str(e).strip() if e else None)
                if not CAM.start():
                    code, detail = CAM.failure()
                    st.error = code + ": " + detail
                    return {"ok": False, "error": code, "detail": detail}, "application/json", 500
                st.error = ""
            return {"ok": True, "gain": CAM.gain, "exposure_us": CAM.exposure}, "application/json", 200
        else:
            return {"ok": False, "error": "not_found"}, "application/json", 404
        return {"ok": True}, "application/json", 200


# ---------------------------------------------------------------- main
class St:
    pass


st = St()
a = CAM = SESSION_ROOT = PAT = OBJ = None


def main():
    global OUT_FD, a, CAM, SESSION_ROOT, PAT, OBJ
    ap = argparse.ArgumentParser(description="BASIR camera focus and calibration server")
    ap.add_argument("--config", default="/home/vns/Desktop/moj/Basir_HIL/config/serial_hil_imx_flight.cfg")
    ap.add_argument("--fake", action="store_true", help="synthetic chessboard camera instead of Argus")
    ap.add_argument("--fake-hold", type=float, default=1.3, help="seconds each fake pose is held")
    ap.add_argument("--port", type=int, default=8091, help="0 = any free port (reported on the ready line)")
    ap.add_argument("--pydir", default=None, help="directory with cv2 (an unzipped opencv-python-headless wheel)")
    ap.add_argument("--no-opencv", action="store_true", help="run as if cv2 were missing (also BASIR_CAMERA_NO_OPENCV=1)")
    ap.add_argument("--session-root", default="~/camcal_sessions")
    ap.add_argument("--session", default=None, help="continue this session directory")
    ap.add_argument("--cols", type=int, default=5, help="inner corners along a row of the board")
    ap.add_argument("--rows", type=int, default=7, help="inner corners along a column")
    ap.add_argument("--square-mm", type=float, default=28.5)
    ap.add_argument("--gain", default="1 4", help='gainrange ("1 1" = the flight setting)')
    ap.add_argument("--exposure-us", default=None, help='"MIN MAX" in microseconds; default = the config\'s range')
    ap.add_argument("--flight-isp", action="store_true", help="keep the config's TNR and edge enhancement")
    ap.add_argument("--start-timeout", type=float, default=8.0)
    ap.add_argument("--ignore-stdin", action="store_true", help="do not exit on stdin EOF")
    a = ap.parse_args()

    # our stdout carries only the JSON lines; what libraries print there (Argus) goes to stderr via a tee
    OUT_FD = os.dup(1)
    rfd, wfd = os.pipe()
    os.dup2(wfd, 1)
    os.close(wfd)

    def tee():
        while True:
            try:
                b = os.read(rfd, 4096)
            except OSError:
                return
            if not b:
                return
            TAIL.append(b.decode(errors="replace"))
            del TAIL[:-50]
            try:
                os.write(2, b)
            except OSError:
                pass
    threading.Thread(target=tee, daemon=True).start()

    try:
        load_libs(a.pydir, a.no_opencv)
    except Exception as e:
        emit({"ready": False, "error": "no_numpy", "detail": "%s: %s" % (type(e).__name__, e)})
        os._exit(2)
    if cv2 is None:
        log("OpenCV unavailable (%s): focus mode only" % CV_ERR)

    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(sig, lambda *_: STOP.set())
    if not a.ignore_stdin:
        def watch_stdin():
            try:
                while os.read(0, 4096):
                    pass
            except OSError:
                pass
            STOP.set()
        threading.Thread(target=watch_stdin, daemon=True).start()

    SESSION_ROOT = os.path.abspath(os.path.expanduser(a.session_root))
    PAT = (a.cols, a.rows)
    OBJ = np.zeros((a.cols * a.rows, 3), np.float32)
    OBJ[:, :2] = np.mgrid[0:a.cols, 0:a.rows].T.reshape(-1, 2) * (a.square_mm / 1000.0)
    st.lock = threading.RLock()
    st.mode, st.auto, st.error = "focus", True, ""
    st.W, st.H = 1456, 1088
    st.focus, st.ema, st.peak, st.bright = {"regions": [], "overall": 0.0, "peak": 0.0}, {}, {}, {}
    st.det, st.pose, st.motion, st.still, st.novel, st.board_frac = None, None, None, 0, False, 0.0
    st.capturing, st.last_seen = False, (0.0, None, None)
    st.t_focus = st.t_detect = 0.0
    new_session(os.path.abspath(os.path.expanduser(a.session)) if a.session else None)
    if a.session and cv2 is not None:
        load_views()

    try:
        srv = ThreadingHTTPServer(("127.0.0.1", a.port), Handler)
    except OSError as e:
        emit({"ready": False, "error": "port_busy", "detail": str(e)})
        os._exit(3)
    srv.daemon_threads = True

    if a.fake:
        CAM = Fake(a.fake_hold)
    else:
        try:
            CAM = Argus(a.config, a.gain, a.exposure_us, a.flight_isp)
        except Exception as e:
            emit({"ready": False, "error": "pipeline_failed", "detail": "config: %s" % e})
            os._exit(4)
    if not CAM.start(a.start_timeout):
        code, detail = CAM.failure()
        emit({"ready": False, "error": code, "detail": detail})
        os._exit(4)
    st.H, st.W = FR.img.shape
    threading.Thread(target=process_loop, daemon=True).start()
    threading.Thread(target=srv.serve_forever, kwargs={"poll_interval": 0.1}, daemon=True).start()
    port = srv.server_address[1]
    emit({"ready": True, "port": port, "opencv": cv2 is not None, "size": [st.W, st.H], "fake": a.fake,
          "session": st.session, "opencv_error": CV_ERR or None})
    log("serving on 127.0.0.1:%d" % port)
    while not STOP.wait(0.2):
        pass
    srv.shutdown()
    CAM.stop()
    log("stopped, %d frames" % FR.seq)
    os._exit(0)


if __name__ == "__main__":
    main()
