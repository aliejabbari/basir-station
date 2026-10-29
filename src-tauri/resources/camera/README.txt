Python wheels for the board (aarch64): the camera page unzips the ones that fit the board's Python into
~/.basir_station/py/<cpXY> on a board that lacks OpenCV's Python binding or numpy. Nothing is installed
system-wide. One set per JetPack:
  JetPack 4 (Python 3.6):  numpy 1.19.5 cp36,  opencv-python-headless 4.6.0.66 (cp36-abi3)
  JetPack 5 (Python 3.8):  numpy 1.24.4 cp38,  opencv-python-headless 4.10.0.84 (cp37-abi3)
  JetPack 6 (Python 3.10): numpy 1.26.4 cp310, opencv-python-headless 4.10.0.84
  JetPack 7 (Python 3.12): numpy 1.26.4 cp312, opencv-python-headless 4.10.0.84
They are kept on the release "board-wheels" (CI downloads them). Refresh one with e.g.:
  pip download --no-deps --only-binary=:all: --platform manylinux2014_aarch64 --platform manylinux_2_17_aarch64 \
      --python-version 38 --implementation cp numpy==1.24.4 -d src-tauri/resources/camera
