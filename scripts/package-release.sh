#!/usr/bin/env bash
# Build on the target OS. Do not install or publish anything.
set -euo pipefail
cd "$(dirname "$0")/.."

case "$(uname -s)" in
    Darwin) platform=macos; bin=Keycap.app/Contents/MacOS ;;
    Linux) platform=linux; bin=keycap/bin ;;
    *) echo "Keycap packages support macOS and Linux." >&2; exit 1 ;;
esac

out="$PWD/target/dist"
mkdir -p "$out"
stage=$(mktemp -d "$out/.stage.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$bin"

KEYCAP_BUNDLED_SERVICE=1 cargo build --release --locked --bin keycap \
    --message-format=json-render-diagnostics > "$stage/build.jsonl"

# Match Cargo's exact build script to the app, even with stale build directories.
python3 - "$stage/build.jsonl" "$stage/$bin" <<'PY'
import json, pathlib, shutil, sys

outputs = {}
with open(sys.argv[1]) as stream:
    for line in stream:
        item = json.loads(line)
        if item["reason"] == "build-script-executed":
            outputs[item["package_id"]] = pathlib.Path(item["out_dir"])
        if item["reason"] == "compiler-artifact" and item.get("executable") and item["target"]["name"] == "keycap":
            app = item
destination = pathlib.Path(sys.argv[2])
shutil.copy(app["executable"], destination / "keycap")
shutil.copy(outputs[app["package_id"]] / "keycap-service", destination)
PY

version=$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)
name="keycap-$version-$platform-$(uname -m)"
if [[ $platform = macos ]]; then
    app="$stage/Keycap.app"
    sed "s/@VERSION@/$version/g" packaging/Info.plist > "$app/Contents/Info.plist"
    icons="$stage/Keycap.iconset"
    mkdir -p "$icons" "$app/Contents/Resources"
    cp packaging/LICENSE-UNICODE "$app/Contents/Resources/"
    for size in 16 32 128 256 512; do
        sips -Z "$size" packaging/keycap.png --out "$icons/icon_${size}x${size}.png" >/dev/null
        sips -Z "$((size * 2))" packaging/keycap.png --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$icons" -o "$app/Contents/Resources/Keycap.icns"
    plutil -lint "$app/Contents/Info.plist"
    codesign --force --sign - "$stage/$bin/keycap-service"
    codesign --force --sign - "$app"
    codesign --verify --deep --strict "$app"
    archive="$name.zip"
    ditto -c -k --keepParent "$app" "$stage/$archive"
else
    mkdir -p "$stage/keycap/share/applications" "$stage/keycap/share/doc/keycap"
    cp packaging/LICENSE-UNICODE "$stage/keycap/share/doc/keycap/"
    cp packaging/keycap.desktop "$stage/keycap/share/applications/app.keycap.chat.desktop"
    icons="$stage/keycap/share/icons/hicolor/scalable/apps"
    mkdir -p "$icons"
    cp packaging/keycap.svg "$icons/app.keycap.chat.svg"
    archive="$name.tar.gz"
    tar -C "$stage" -czf "$stage/$archive" keycap
fi
mv "$stage/$archive" "$out/$archive"
echo "$out/$archive"
