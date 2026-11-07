# IMX296 camera driver for L4T 36.4.x (JetPack 6.2)

The Station installs these files on a new board (`Action::InstallCameraDriver`, see
`crates/station-core/src/camera_driver.rs`). They come from the `prebuilt/` folder of the
`imx296-jetson-driver` project on the development PC (2026-06-08 build); nothing is built here.

| File | md5 | What |
|---|---|---|
| `nv_imx296.ko` | `bae89d4d9bfcdc9e09330a7f3dab5bbc` | tegracam out-of-tree sensor driver, vermagic `5.15.148-tegra SMP preempt mod_unload modversions aarch64`, depends on `tegra-camera` |
| `tegra234-camera-imx296-a603-portA-pol0.dtbo` | `59e88a9a65ea02dedcb595002ae9a036` | Seeed reComputer A603, W9 connector (`serial_a`, port-index 0, lane polarity 0, i2c@3180000) |
| `tegra234-camera-imx296-devkit.dtbo` | `4de20999f2fdb7a44054530555167733` | NVIDIA Orin Nano devkit, J20/CAM0 (`serial_b`, port-index 1, lane polarity 6, cam_i2cmux) |

On the board: the module goes to `/lib/modules/$(uname -r)/extra/` (and over any copy under
`updates/`), `depmod -a`, `/etc/modules-load.d/imx296.conf` loads it at boot, the overlay goes to
`/boot/` and an extlinux entry with `OVERLAYS` becomes the default (the original entry stays as a
fallback). A reboot applies the overlay.

The kernel driver is GPL-2.0; see `LICENSE`.
