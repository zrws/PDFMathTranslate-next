#!/usr/bin/env bash
# Build the standalone translation worker without the desktop or Python runtime.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
dest=${1:?Usage: build-native-worker.sh NEW_OUTPUT_DIRECTORY}
revision=d45e6480f967d2ef297143c93582a11942a15f87
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
git init -q "$work"
git -C "$work" fetch --depth=1 "${BRAYER_REPOSITORY:-https://github.com/Snowyyyyyy1/brayer.git}" "$revision"
git -C "$work" checkout -q --detach "$revision"
git -C "$work" apply "$root/build/patches/brayer-desktop.patch"
cp "$root/desktop/RustHost/engine/src/matrix_core.rs" "$work/src/engine/text_engine/"
cp "$root/desktop/RustHost/brayer-worker.rs" "$work/src/bin/pdfmath-brayer.rs"
mkdir -p "$work/src/bin/navigation"
cp "$root/desktop/RustHost/navigation.rs" "$work/src/bin/navigation/mod.rs"
target=${CARGO_TARGET_DIR:-"$work/target"}
mkdir -p "$target"
target=$(cd "$target" && pwd)
(cd "$work" && cargo build --locked --profile "${PROFILE:-release}" --target-dir "$target" --bin pdfmath-brayer)
profile=${PROFILE:-release}
if [[ "$profile" == dev ]]; then profile=debug; fi
mkdir "$dest"
cp "$target/$profile/pdfmath-brayer" "$work"/{LICENSE-APACHE,LICENSE-MIT,NOTICE} "$dest/"
if [[ "${BUILD_DESKTOP:-0}" == 1 ]]; then
    cargo build --manifest-path "$root/desktop/RustHost/native/Cargo.toml" \
        --locked --profile "${PROFILE:-release}" --target-dir "$target" --bin pdfmath-native
    cp "$target/$profile/pdfmath-native" "$dest/"
fi
