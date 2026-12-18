#!/usr/bin/env bash
# Renders the app icon from its SVG sources in assets/brand: PNGs at every desktop size, a macOS
# iconset and Cueframe.icns. 16 and 32 px come from icon-small.svg, which is drawn for them.
# Needs FFmpeg built with librsvg (the mise one is) and, for the .icns, macOS iconutil.
set -euo pipefail
cd "$(dirname "$0")/../assets/brand"
render() { # source size output
  ffmpeg -hide_banner -loglevel error -y -width "$2" -height "$2" -i "$1" -frames:v 1 "$3"
}
mkdir -p png
for size in 16 32; do render icon-small.svg "$size" "png/icon-$size.png"; done
for size in 48 64 128 256 512 1024; do render icon.svg "$size" "png/icon-$size.png"; done
ffmpeg -hide_banner -loglevel error -y -i logo.svg -frames:v 1 png/logo.png
if command -v iconutil >/dev/null; then
  set=$(mktemp -d)/Cueframe.iconset
  mkdir -p "$set"
  cp png/icon-16.png "$set/icon_16x16.png"
  cp png/icon-32.png "$set/icon_16x16@2x.png"
  cp png/icon-32.png "$set/icon_32x32.png"
  cp png/icon-64.png "$set/icon_32x32@2x.png"
  cp png/icon-128.png "$set/icon_128x128.png"
  cp png/icon-256.png "$set/icon_128x128@2x.png"
  cp png/icon-256.png "$set/icon_256x256.png"
  cp png/icon-512.png "$set/icon_256x256@2x.png"
  cp png/icon-512.png "$set/icon_512x512.png"
  cp png/icon-1024.png "$set/icon_512x512@2x.png"
  iconutil -c icns -o Cueframe.icns "$set"
fi
