Python wheels for the board (aarch64, CPython 3.10, JetPack 6): the camera page unzips them into
~/.basir_station/py on a board that lacks OpenCV's Python binding or numpy. Nothing is installed
system-wide. Refresh with:
  pip download --no-deps --only-binary=:all: --platform manylinux2014_aarch64 --python-version 3.10 \
      opencv-python-headless==4.10.0.84 numpy==1.26.4 -d src-tauri/resources/camera
