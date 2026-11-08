# Source this before cargo/npm on the development PC: the root partition is nearly full, so the
# cargo cache, the build output, temporary files and the bundler's tool cache live on the second drive.
export CARGO_HOME=/home/jabbari/nv2/basir_build/cargo-home
# One target dir PER CHECKOUT (worktrees included): cargo gives workspace members a path-independent
# metadata hash, so a target dir shared between two checkouts reuses one's station-core as "fresh" in the other.
export CARGO_TARGET_DIR=/data/station_targets/$(basename "$(git rev-parse --show-toplevel 2>/dev/null || pwd)")
export npm_config_cache=/home/jabbari/nv2/basir_build/npm-cache
# temp files on ext4: the NTFS drive rejects ":" in file names, which some tests create
export TMPDIR=/data/station_targets/tmp
export XDG_CACHE_HOME=/home/jabbari/nv2/basir_build/xdg-cache
mkdir -p "$TMPDIR" "$XDG_CACHE_HOME"
