#!/bin/sh
# Makes the pictures built into the app (crates/mappie/art) from the logo
# images beside this script. Needs ImageMagick 7. Run it after changing one
# of them, and commit what it makes.
set -eu
cd "$(dirname "$0")"
out=../crates/mappie/art
tmp=$(mktemp -d)
trap 'rm -r "$tmp"' EXIT

# The wordmark and the three small marks beside the mascot are dark brown,
# which can't be seen on the app's dark background. There they're the cream
# of the mascot's floor.
cream='#f4d7a4'
# Around the three marks and nothing else, in mappie-icon.png.
marks='polygon 882,600 1023,600 1023,800 866,800 866,665 882,640'

magick -size 1024x1024 xc:none -fill white -draw "$marks" "$tmp/marks.png"
magick mappie-icon.png "$tmp/marks.png" -compose DstIn -composite \
    -fill "$cream" -colorize 100 "$tmp/cream.png"
magick mappie-icon.png "$tmp/marks.png" -compose DstOut -composite \
    "$tmp/plain.png"

# The welcome screen's and the About window's: no margins, and no bigger
# than they're ever shown.
magick "$tmp/plain.png" "$tmp/cream.png" -compose Over -composite \
    -trim +repage -filter Lanczos -resize 640x640 \
    -strip -define png:compression-level=9 "$out/mascot.png"
magick mappie-wordmark.png -trim +repage -filter Lanczos -resize 800x \
    -fill "$cream" -colorize 100 \
    -strip -define png:compression-level=9 "$out/wordmark.png"

# The icon leaves the marks out, which would only make the mascot smaller.
magick "$tmp/plain.png" -trim +repage \
    -background none -gravity center -extent 872x872 "$tmp/icon.png"
sizes=""
for size in 16 20 24 32 40 48 64 128 256; do
    magick "$tmp/icon.png" -filter Lanczos -resize "${size}x${size}" \
        -strip -define png:compression-level=9 "PNG32:$tmp/$size.png"
    sizes="$sizes $tmp/$size.png"
done
cp "$tmp/256.png" "$out/icon.png"
# shellcheck disable=SC2086
magick $sizes -type TrueColorAlpha "$out/mappie.ico"
