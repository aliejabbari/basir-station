Board tools: files the new-board wizard puts on a freshly flashed Jetson that has no internet (NVIDIA's
apt repository answers 403 here, so nothing depends on it):
  nvidia-l4t-gstreamer_<L4T>_arm64.deb   NVIDIA's Argus/nvvidconv GStreamer plugins, missing from the L4T
                                         sample rootfs (BASIR fails with no element "nvarguscamerasrc");
                                         installed with dpkg -i after its Depends are checked on the board
  cmake-<version>-linux-aarch64.tar.gz   portable CMake, unpacked into ~/tools on the board to build BASIR
  SHA256SUMS                             their checksums; every file is checked before it is used
They are kept on the private release "board-tools" (CI downloads them into this folder). The Station also
keeps its own copy in its data folder (board-tools/), filled from here, from a file the operator picks, or
with `gh release download board-tools -R aliejabbari/basir-station` on a computer logged in to GitHub.
