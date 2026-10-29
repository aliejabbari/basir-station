# Source this before cargo/npm on the development PC: the root partition is nearly full, so the
# cargo cache, the build output, temporary files and the bundler's tool cache live on the second drive.
export CARGO_HOME=/home/jabbari/nv2/basir_build/cargo-home
export CARGO_TARGET_DIR=/home/jabbari/nv2/basir_build/station2-target
export npm_config_cache=/home/jabbari/nv2/basir_build/npm-cache
export TMPDIR=/home/jabbari/nv2/basir_build/tmp
export XDG_CACHE_HOME=/home/jabbari/nv2/basir_build/xdg-cache
mkdir -p "$TMPDIR" "$XDG_CACHE_HOME"
