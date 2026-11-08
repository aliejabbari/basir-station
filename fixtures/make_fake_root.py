#!/usr/bin/env python3
"""
Completes a fake Jetson root for probe tests and the station's demo mode.

The BASIR parts (unit files, run scripts, configs, binaries, a real run) are real files
extracted from the vns software copy of 2026-10-17; this script adds the system side
(/proc, /sys, /etc, /dev, command outputs) that an archive cannot hold.

  make_fake_root.py ROOT [--variant vns|troubled]

vns       the vns board as it was deployed: 06314e5 behind the Basir_HIL symlink, 8244240
          kept, MAXN_SUPER, basir-hil running, MOHAJER not yet sending.
troubled  the same tree with the faults the station must flag: a full disk, a hot SoC,
          basir-hil in a restart loop, a 1970 clock, a missing DEM, a stray manual basir
          holding the serial port, and a binary replaced under the running service.
"""
import argparse
import os
import shutil
import time


def w(root, path, text, mode=None):
    p = root + path
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "w") as fh:
        fh.write(text)
    if mode:
        os.chmod(p, mode)


def link(root, path, target):
    p = root + path
    os.makedirs(os.path.dirname(p), exist_ok=True)
    if os.path.lexists(p):
        os.unlink(p)
    os.symlink(target, p)


def proc(root, pid, comm, cmdline, exe, cwd, start_ticks, utime, rss_kb, fds, uid=1000, threads=12):
    base = "/proc/%d" % pid
    w(root, base + "/comm", comm + "\n")
    w(root, base + "/cmdline", "\0".join(cmdline) + "\0")
    rest = ["S", "1", str(pid), str(pid), "0", "-1", "4194560", "100", "0", "0", "0",
            str(utime), str(utime // 4), "0", "0", "20", "0", str(threads), "0", str(start_ticks)]
    w(root, base + "/stat", "%d (%s) %s\n" % (pid, comm, " ".join(rest + ["0"] * 30)))
    w(root, base + "/status", "Name:\t%s\nState:\tS (sleeping)\nUid:\t%d\t%d\t%d\t%d\nVmRSS:\t%d kB\n"
      % (comm, uid, uid, uid, uid, rss_kb))
    if exe:
        link(root, base + "/exe", exe)
    if cwd:
        link(root, base + "/cwd", cwd)
    for i, t in enumerate(fds):
        link(root, "%s/fd/%d" % (base, i + 3), t)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("root")
    ap.add_argument("--variant", default="vns", choices=("vns", "troubled"))
    a = ap.parse_args()
    R = a.root.rstrip("/")
    bad = a.variant == "troubled"
    M = "/home/vns/Desktop/moj"
    uptime = 4321.5 if not bad else 95.2

    # identity
    w(R, "/etc/hostname", "vns\n" if not bad else "vns-03\n")
    w(R, "/etc/os-release", 'PRETTY_NAME="Ubuntu 22.04.5 LTS"\nNAME="Ubuntu"\nVERSION_ID="22.04"\n')
    w(R, "/etc/nv_tegra_release", "# R36 (release), REVISION: 4.3, GCID: 38968081, BOARD: generic, "
      "EABI: aarch64, DATE: Wed Jan  8 01:49:37 UTC 2025\n")
    w(R, "/etc/timezone", "Asia/Tehran\n")
    w(R, "/etc/machine-id", "5b0e2a1c9d8f4e7a8c6b4d2e0f1a3b5c\n")
    w(R, "/proc/device-tree/serial-number", ("1423125011012" if not bad else "1423125010459") + "\0")
    w(R, "/proc/device-tree/model", "NVIDIA Jetson Orin Nano Engineering Reference Developer Kit Super\0")
    w(R, "/proc/uptime", "%.2f %.2f\n" % (uptime, uptime * 5.1))
    w(R, "/proc/sys/kernel/random/boot_id", "8d3f0c52-4b7e-4a51-9c1e-2f6a7b8c9d0e\n")
    w(R, "/_cmd/uname.txt", "5.15.148-tegra aarch64\n")
    w(R, "/_cmd/id.txt", "user=vns home=/home/vns groups=vns,adm,dialout,video,sudo,gpio,i2c\n")
    board_time = 1729764000.0 if not bad else 95.2   # the troubled board booted into 1970
    if not bad:
        board_time = time.time() - 3 * 86400        # an RTC two-three days behind, as on vns-desktop
    w(R, "/_cmd/time.txt", "%.3f\n" % board_time)
    w(R, "/sys/class/rtc/rtc0/name", "rtc-tegra\n" if not bad else "rtc-tegra\n")
    w(R, "/sys/class/rtc/rtc0/since_epoch", "%d\n" % int(board_time))

    # network
    eth = "/sys/devices/platform/bus@0/2310000.ethernet/net/eth0"
    w(R, eth + "/address", "3c:6d:66:b4:75:c2\n" if bad else "48:b0:2d:d8:41:7a\n")
    w(R, eth + "/operstate", "up\n")
    w(R, eth + "/speed", "100\n" if bad else "1000\n")
    w(R, eth + "/carrier", "1\n")
    link(R, "/sys/class/net/eth0", "../../devices/platform/bus@0/2310000.ethernet/net/eth0")
    br = "/sys/devices/virtual/net/l4tbr0"
    w(R, br + "/address", "e2:1f:4a:6b:2c:11\n")
    w(R, br + "/operstate", "down\n")
    w(R, br + "/carrier", "0\n")
    link(R, "/sys/class/net/l4tbr0", "../../devices/virtual/net/l4tbr0")
    ip = "10.0.0.3/24"
    w(R, "/_cmd/ip_addr.txt", "2: eth0    inet %s brd 10.0.0.255 scope global noprefixroute eth0\\       "
      "valid_lft forever preferred_lft forever\n" % ip)

    # software
    for n in ("libnvinfer.so.10", "libnvinfer.so.10.3.0", "libcudnn.so.9", "libcudnn.so.9.3.0",
              "libopencv_core.so.4.5d", "libopencv_core.so.4.5.4d", "libgstreamer-1.0.so.0",
              "libgstreamer-1.0.so.0.2003.0"):
        w(R, "/usr/lib/aarch64-linux-gnu/" + n, "")
    os.makedirs(R + "/usr/local/cuda-12.6", exist_ok=True)
    w(R, "/usr/local/cuda/version.json", '{"cuda": {"name": "CUDA SDK", "version": "12.6.68"}}\n')
    w(R, "/usr/sbin/nvargus-daemon", "")

    # health
    w(R, "/proc/loadavg", "2.41 2.10 1.95 3/412 4567\n" if not bad else "7.80 6.90 5.10 9/455 4999\n")
    stat_lines = ["cpu  %d 0 %d %d %d 0 120 0 0 0" % (51234, 20311, 981230, 1203)]
    for i in range(6):
        stat_lines.append("cpu%d %d 0 %d %d %d 0 20 0 0 0" % (i, 8539, 3385, 163538, 200))
    w(R, "/proc/stat", "\n".join(stat_lines) + "\nintr 1\nctxt 1\n")
    mem_avail = 3123456 if not bad else 312345
    w(R, "/proc/meminfo", "MemTotal:        7802364 kB\nMemFree:          812345 kB\nMemAvailable:    %d kB\n"
      "Buffers:           12345 kB\nCached:          2345678 kB\nSwapTotal:       3901168 kB\n"
      "SwapFree:        %d kB\nCmaTotal:         262144 kB\nCmaFree:          201234 kB\n"
      % (mem_avail, 3901168 if not bad else 1200000))
    zones = [("cpu-thermal", 51.8), ("gpu-thermal", 49.6), ("cv0-thermal", 48.9), ("cv1-thermal", 49.1),
             ("cv2-thermal", 48.7), ("soc0-thermal", 50.2), ("soc1-thermal", 49.9), ("tj-thermal", 52.4)]
    if bad:
        zones = [(z, t + 41.0) for z, t in zones]
    for i, (z, t) in enumerate(zones):
        w(R, "/sys/class/thermal/thermal_zone%d/type" % i, z + "\n")
        w(R, "/sys/class/thermal/thermal_zone%d/temp" % i, "%d\n" % int(t * 1000))
    w(R, "/sys/devices/platform/bus@0/17000000.gpu/load", "312\n" if not bad else "990\n")
    for k, v in (("cur_freq", 1020000000), ("max_freq", 1020000000), ("min_freq", 306000000)):
        w(R, "/sys/class/devfreq/17000000.gpu/" + k, "%d\n" % v)
    w(R, "/sys/class/devfreq/17000000.gpu/governor", "nvhost_podgov\n")
    for i in range(6):
        w(R, "/sys/devices/system/cpu/cpu%d/cpufreq/scaling_cur_freq" % i, "1728000\n")
        w(R, "/sys/devices/system/cpu/cpu%d/cpufreq/cpuinfo_max_freq" % i, "1728000\n")
    w(R, "/etc/nvpmodel.conf", "< PM_CONFIG DEFAULT=1 >\n< POWER_MODEL ID=0 NAME=15W >\n"
      "< POWER_MODEL ID=1 NAME=25W >\n< POWER_MODEL ID=2 NAME=MAXN_SUPER >\n< POWER_MODEL ID=3 NAME=7W >\n")
    w(R, "/var/lib/nvpmodel/status", "pmode:0002 fmode:quiet\n" if not bad else "pmode:0000 fmode:quiet\n")
    hw = "/sys/bus/i2c/drivers/ina3221/1-0040/hwmon/hwmon1"
    for i, (label, mv, ma) in enumerate((("VDD_IN", 5080, 2140), ("VDD_CPU_GPU_CV", 5072, 790),
                                         ("VDD_SOC", 5072, 540)), start=1):
        w(R, "%s/in%d_label" % (hw, i), label + "\n")
        w(R, "%s/in%d_input" % (hw, i), "%d\n" % mv)
        w(R, "%s/curr%d_input" % (hw, i), "%d\n" % (ma * (2 if bad else 1)))
    w(R, "/sys/class/hwmon/hwmon0/name", "pwmfan\n")
    w(R, "/sys/class/hwmon/hwmon0/pwm1", "120\n" if not bad else "255\n")
    w(R, "/sys/class/hwmon/hwmon2/name", "pwm_tach\n")
    w(R, "/sys/class/hwmon/hwmon2/rpm", "2850\n" if not bad else "0\n")
    w(R, "/sys/class/hwmon/hwmon1/name", "ina3221\n")
    for i in range(1, 4):
        w(R, "/sys/class/hwmon/hwmon1/oc%d_event_cnt" % i, "0\n" if not bad else "3\n")
    w(R, "/proc/mounts", "/dev/nvme0n1p1 / ext4 rw,relatime 0 0\n" if not bad else
      "/dev/mmcblk0p1 / ext4 rw,relatime 0 0\n")
    gb = 1 << 30
    w(R, "/_cmd/statvfs.txt", "/ %d %d %d 61054976 59000000\n" % (
        (937 * gb, 412 * gb, 365 * gb) if not bad else (58 * gb, int(2.1 * gb), int(0.4 * gb))))

    # services (as systemctl would answer)
    hil_active = ("active", "running", 1234, 0, "success") if not bad else ("activating", "auto-restart", 0, 47,
                                                                            "exit-code")
    workdir = M + "/Basir_HIL"
    w(R, "/_cmd/list_unit_files.txt", "basir-agent.service  enabled enabled\nbasir-bridge.service enabled enabled\n"
      "basir-hil.service    enabled enabled\ncamera_logger.service disabled enabled\n")
    blocks = []

    def unit(name, desc, active, sub, enabled, pid, restarts, result, frag, wd, exe, user, enter_us):
        blocks.append("\n".join([
            "Id=" + name, "Description=" + desc, "LoadState=loaded" if frag else "LoadState=not-found",
            "ActiveState=" + active, "SubState=" + sub, "UnitFileState=" + enabled, "MainPID=%d" % pid,
            "NRestarts=%d" % restarts, "Result=" + result, "FragmentPath=" + frag, "DropInPaths=",
            "WorkingDirectory=" + wd,
            "ExecStart={ path=%s ; argv[]=%s ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; "
            "pid=0 ; code=(null) ; status=0/0 }" % (exe, exe) if exe else "ExecStart=",
            "User=" + user, "Restart=on-failure", "ActiveEnterTimestampMonotonic=%d" % enter_us,
            "InactiveEnterTimestampMonotonic=0", "ExecMainStartTimestampMonotonic=%d" % enter_us,
            "ExecMainStatus=%d" % (0 if result == "success" else 1), "ExecMainCode=0"]))

    unit("basir-hil.service", "Basir HIL service (runs build/basir with serial_hil_python_like.cfg)",
         hil_active[0], hil_active[1], "enabled", hil_active[2], hil_active[3], hil_active[4],
         "/etc/systemd/system/basir-hil.service", workdir, workdir + "/run_basir_hil.sh", "vns",
         int((uptime - 4200) * 1e6) if not bad else 0)
    unit("basir-bridge.service", "Basir Masih web bridge (JSONL pty for basir + LAN UI on :8765)", "active",
         "running", "enabled", 1200, 0, "success", "/etc/systemd/system/basir-bridge.service", workdir,
         "/usr/bin/python3", "vns", int(20e6))
    unit("basir-agent.service", "Basir manual-test agent (camera + serial for the deployment station)",
         "active", "running", "enabled", 1100, 0, "success", "/etc/systemd/system/basir-agent.service",
         "/opt/basir-agent", "/usr/bin/python3", "root", int(19e6))
    unit("camera_logger.service", "Camera Logger (C++) - Camera + Mohajer serial sync recording", "inactive",
         "dead", "disabled", 0, 0, "success", "/etc/systemd/system/camera_logger.service",
         "/home/vns/BASIR-1-nvj-main/Services/Loger/Camera_Loger",
         "/home/vns/BASIR-1-nvj-main/Services/Loger/Camera_Loger/build/camera_logger", "vns", 0)
    unit("nvargus-daemon.service", "Argus daemon", "active", "running", "enabled", 900, 0, "success",
         "/etc/systemd/system/nvargus-daemon.service", "", "/usr/sbin/nvargus-daemon", "root", int(8e6))
    w(R, "/_cmd/systemctl_show.txt", "\n\n".join(blocks) + "\n")
    w(R, "/etc/systemd/system/nvargus-daemon.service", "[Service]\nExecStart=/usr/sbin/nvargus-daemon\n")

    # BASIR tree: Basir_HIL -> Basir_HIL_06314e5, history, service logs, a run
    link(R, M + "/Basir_HIL", "Basir_HIL_06314e5")
    w(R, M + "/basir_symlink_history.txt", "1791547200 Basir_HIL_b82cace -> Basir_HIL_e94ae58\n"
      "1791633600 Basir_HIL_e94ae58 -> Basir_HIL_aaf4cce\n1791806400 Basir_HIL_aaf4cce -> Basir_HIL_b82cace\n"
      "1792368000 Basir_HIL_b82cace -> Basir_HIL_8244240\n1792238400 Basir_HIL_8244240 -> Basir_HIL_06314e5\n")
    for b in ("Basir_HIL_06314e5", "Basir_HIL_8244240"):
        logs = R + M + "/" + b + "/run_outputs/service_logs"
        os.makedirs(logs, exist_ok=True)
    w(R, M + "/Basir_HIL_06314e5/run_outputs/service_logs/basir_service.log",
      "Starting basir at Thu Oct 17 10:02:11 +0330 2026\n[INFO] Config: serial_hil_imx_flight.cfg\n"
      "[INFO] LoMa TensorRT engine loaded (loma_e2e_416_1200_m16_typed.engine)\n"
      "[INFO] Camera: IMX296 via Argus 1456x1088 @ 10 fps\n[INFO] Serial /dev/ttyTHS1 @ 921600 open\n"
      "[INFO] Waiting for MOHAJER packets...\n" + ("[10:05:40/INF] Serial HIL: idle\u2026 MOHAJER pkts=0 bytes=0 (send telemetry to see traffic)\n" if bad else
                                                  "[10:05:40/INF] Loaded config from: /home/vns/Desktop/moj/Basir_HIL/config/serial_hil_imx_flight.cfg\n"
                                                  "[10:05:42/INF] Serial HIL: idle\u2026 MOHAJER pkts=54321 bytes=868000 (send telemetry to see traffic)\n") + ("[ERROR] DEM open failed: /home/vns/Desktop/moj/data/map/DEM/"
                                                  "esfahan.tif\nterminate called after throwing an instance of "
                                                  "'std::runtime_error'\n" if bad else ""))
    w(R, M + "/Basir_HIL_06314e5/run_outputs/service_logs/masih_bridge.log",
      "Basir UI PTY: /tmp/basir_ui_pty -> /dev/pts/1\nOpen UI: http://10.0.0.3:8765/\n")
    arch = "/home/vns/Desktop/Important_temp/run_outputs"
    src_run = R + M + "/Basir_HIL_06314e5/serial_full_track_test/run_data"
    flight = R + arch + "/run_20260907_101912_161"
    if os.path.isdir(src_run) and not os.path.isdir(flight):
        shutil.copytree(src_run, flight)
    for n in (150, 155, 160):
        d = R + arch + "/run_20260907_101912_%d" % n
        os.makedirs(d, exist_ok=True)
        with open(d + "/frames_log.tsv", "w") as fh:
            fh.write("wall_unix_sec\tfus_lat_deg\tfus_alt_m\n")
        with open(d + "/basir.log", "w") as fh:
            fh.write("[INFO] Waiting for MOHAJER packets...\n")

    # recordings with known contents (1 Hz instead of 10-15 Hz keeps the files small):
    #   a BASIR camera-HIL run: 4 min on the ground, 16 min flying (speed 40 m/s, climbing to 1900 m),
    #   5 min after landing; the log kept going 30 min after the frame log stopped (a full disk)
    import math
    run_d = R + arch + "/run_20260907_123456_170"
    os.makedirs(run_d + "/frames", exist_ok=True)
    head = ("mohajer_frame_counter\tt_capture_sec\twall_unix_sec\tpair_dt_ms\tfus_lat_deg\tfus_lon_deg\tfus_alt_m\t"
            "fus_roll_deg\tfus_pitch_deg\tfus_yaw_deg\tfus_vn_mps\tfus_ve_mps\tfus_vd_mps\timu_acc_x_g\timu_acc_y_g\t"
            "imu_acc_z_g\timu_gyr_x_dps\timu_gyr_y_dps\timu_gyr_z_dps\tfile\n")
    t0 = 1790000000.0
    with open(run_d + "/frames_log.tsv", "w") as fh:
        fh.write(head)
        for i in range(1500):
            fly = 240 <= i < 1200
            alt = 1500.0 if i < 240 else (1500.0 + min(i - 240, 400) if i < 1200 else 1500.0)
            ax = 0.4 * math.sin(i) if fly else 0.0
            fh.write("%d\t%.3f\t%.3f\t1.5\t32.9\t51.4\t%.1f\t0\t0\t0\t%.2f\t0\t0\t%.4f\t0\t-9.8\t0\t0\t0\tframe_%09d.jpg\n" % (
                3000 + 10 * i, t0 + i, t0 + i, alt, 40.0 if fly else 0.0, ax, 3000 + 10 * i))
            if i % 1 == 0:
                open(run_d + "/frames/frame_%09d.jpg" % (3000 + 10 * i), "wb").close()
    with open(run_d + "/basir.log", "w") as fh:
        fh.write("[16:00:00/INF] Loaded config from: x.cfg\n")
    os.utime(run_d + "/frames_log.tsv", (t0 + 1500, t0 + 1500))
    os.utime(run_d + "/basir.log", (t0 + 1500 + 1800, t0 + 1500 + 1800))
    #   a camera-logger session: no position in any packet, 13 % of the images never written, the flight
    #   only visible as airframe vibration (minutes 5-20)
    lg = R + "/home/vns/Camera_logger/15_2023-11-21_20-57-20"
    os.makedirs(lg, exist_ok=True)
    cols = ["frame_index", "camera_unix", "camera_human", "matchbox_frame_counter", "serial_unix", "serial_lag_ms", "exposure", "gain",
            "imu_acc_x", "imu_acc_y", "imu_acc_z", "imu_gyr_x", "imu_gyr_y", "imu_gyr_z", "nav_euler_r", "nav_euler_p", "nav_euler_y",
            "nav_vn", "nav_ve", "nav_vd", "nav_lat", "nav_lon", "nav_alt", "fus_euler_r", "fus_euler_p", "fus_euler_y", "fus_vn",
            "fus_ve", "fus_vd", "fus_lat", "fus_lon", "fus_alt", "f9p_lat", "f9p_lon", "f9p_height", "f9p_fix_type", "cam_pts_ms",
            "cam_mono_ms", "serial_packet_bytes"]
    with open(lg + "/timestamps.txt", "w") as fh:
        fh.write("\t".join(cols) + "\n")
        for i in range(1500):
            row = dict.fromkeys(cols, "0")
            row.update(frame_index=str(i), camera_unix="%.6f" % (1700600242.0 + i), matchbox_frame_counter=str(3689 + 10 * i),
                       imu_acc_x="%.4f" % (9.0 * math.sin(i) if 300 <= i < 1200 else 0.0), imu_acc_z="-9.79",
                       serial_packet_bytes="72")
            fh.write("\t".join(row[c] for c in cols) + "\n")
    for i in range(1500):
        if i % 8 != 5:                        # one image in eight missing: 87 % present
            open(lg + "/frame_%06d.jpg" % i, "wb").close()
    with open(lg + "/serial_full.txt", "w") as fh:
        fh.write("serial_unix\trecv_monotonic\n" + "".join("%d\t%d\n" % (i, i) for i in range(9000)))
    #   a session whose disk filled: the camera kept saving, no packet was ever attached
    lg2 = R + "/home/vns/Camera_logger/16_2023-11-21_22-10-00"
    os.makedirs(lg2, exist_ok=True)
    with open(lg2 + "/timestamps.txt", "w") as fh:
        fh.write("\t".join(cols) + "\n")
        for i in range(400):
            row = dict.fromkeys(cols, "0")
            row.update(frame_index=str(i), camera_unix="%.6f" % (1700610000.0 + i))
            fh.write("\t".join(row[c] for c in cols) + "\n")
    for i in range(400):
        open(lg2 + "/frame_%06d.jpg" % i, "wb").close()
    w(R, "/opt/basir-agent/release.json", '{\n  "commit": "06314e5f91a6ca730f2e851ebe0b5e9a34d93d7e",\n'
      '  "branch": "classical-tile-mosaic",\n  "deployed_at": "2026-10-17",\n  "protocol": "legacy",\n'
      '  "basir_sha256": "%s",\n  "config": "serial_hil_imx_flight.cfg",\n  "station": "basir-station"\n}\n'
      % ("0" * 64))

    # data the configs point at
    for z, xs in (("18", (166700, 166701, 166702)),):
        for x in xs:
            t = R + M + "/data/map/Sattlite/merged_all/%s/%d/101900.png" % (z, x)
            os.makedirs(os.path.dirname(t), exist_ok=True)
            with open(t, "wb") as fh:
                fh.write(b"\xff\xd8\xff\xe0fakejpeg")
    if not bad:
        w(R, M + "/data/map/DEM/esfahan.tif", "II*\0fake-dem")
    w(R, M + "/data/Kashan_2/timestamps.txt", "frame\tt\n1\t0.1\n")
    w(R, M + "/data/Kashan_2/timestamps_gps.txt", "frame\tt\n1\t0.1\n")
    w(R, M + "/LoMa/engines/loma_e2e_416_1200_m16_typed.engine", "fake-engine")
    for d in ("tensorrt", "cuda", "cudnn", "opencv"):
        os.makedirs(R + M + "/runtime_libs/" + d, exist_ok=True)
    os.makedirs(R + M + "/libs/onnxruntime_gpu_124/lib", exist_ok=True)

    # devices; the bridge's pty exists on a healthy board (a plain file: a symlink would
    # resolve outside the fake root)
    for d in ("/dev/ttyTHS1", "/dev/ttyTHS2", "/dev/video0", "/dev/pts/1"):
        w(R, d, "")
    # the UART controllers behind the ttys, as JetPack 6 on Orin names them (pins 8/10 = UARTA)
    for tty, ctl in (("ttyTHS1", "3100000.serial"), ("ttyTHS2", "3140000.serial")):
        os.makedirs(R + "/sys/devices/platform/bus@0/" + ctl, exist_ok=True)
        link(R, "/sys/class/tty/%s/device" % tty, "../../../devices/platform/bus@0/" + ctl)
    if not bad:
        w(R, "/tmp/basir_ui_pty", "")
    elif os.path.lexists(R + "/tmp/basir_ui_pty"):
        os.unlink(R + "/tmp/basir_ui_pty")
    w(R, "/sys/class/video4linux/video0/name", "vi-output, imx296 9-001a\n")
    usb = "/sys/bus/usb/devices/1-2"
    for k, v in (("idVendor", "0403"), ("idProduct", "6001"), ("product", "FT232R USB UART"),
                 ("manufacturer", "FTDI"), ("speed", "12")):
        w(R, usb + "/" + k, v + "\n")

    # processes
    exe = M + "/Basir_HIL_06314e5/build/basir"
    tck_start = int((uptime - 4190) * 100)
    if not bad:
        proc(R, 1234, "basir", [workdir + "/build/basir", workdir + "/config/serial_hil_imx_flight.cfg"],
             exe, M + "/Basir_HIL_06314e5", tck_start, 412345, 1612345,
             ["/dev/ttyTHS1", "/dev/pts/1", "/dev/video0"], threads=31)
    else:
        proc(R, 2345, "basir", ["./build/basir", "config/serial_hil_python_like.cfg", "--max-frames", "500"],
             M + "/Basir_HIL_8244240/build/basir", M + "/Basir_HIL_8244240", 4000, 9000, 1400000,
             ["/dev/ttyTHS1"], threads=28)
    proc(R, 1200, "python3", ["/usr/bin/python3", "-u", workdir + "/tools/masih_web_bridge.py", "--bind",
                              "0.0.0.0", "--port", "8765", "--pty", "/tmp/basir_ui_pty"],
         "/usr/bin/python3.10", workdir, 2000, 1200, 21000, ["/dev/ptmx"])
    proc(R, 900, "nvargus-daemon", ["/usr/sbin/nvargus-daemon"], None, None, 800, 4000, 30000, [], uid=0)
    proc(R, 4567, "bash", ["-bash"], "/usr/bin/bash", "/home/vns", 3000, 10, 5000, ["/dev/pts/0"])
    print("fake root ready:", R, a.variant)


if __name__ == "__main__":
    main()
