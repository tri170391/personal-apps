#!/bin/bash
set -euo pipefail

work="$(mktemp -d /tmp/aio-gpano-functional.XXXXXX)"
trap 'rm -rf "$work"' EXIT

cp /test/input.tif "$work/input.tif"
sed "s|/test/input.tif|$work/input.tif|g" /test/test.pto > "$work/test.pto"

echo '[TEST] Adding GPano metadata to the synthetic input TIFF'
exiftool -overwrite_original \
  -XMP-GPano:ProjectionType=equirectangular \
  -XMP-GPano:UsePanoramaViewer=True \
  -XMP-GPano:FullPanoWidthPixels=128 \
  -XMP-GPano:FullPanoHeightPixels=96 \
  -XMP-GPano:CroppedAreaImageWidthPixels=128 \
  -XMP-GPano:CroppedAreaImageHeightPixels=96 \
  -XMP-GPano:CroppedAreaLeftPixels=0 \
  -XMP-GPano:CroppedAreaTopPixels=0 \
  "$work/input.tif" >/dev/null

echo '[TEST] Running the standard hugin_executor pipeline'
hugin_executor -s -t 2 -p "$work/out" "$work/test.pto" >"$work/hugin.log" 2>&1 || {
  cat "$work/hugin.log"
  echo '[FAIL] hugin_executor failed' >&2
  exit 1
}
cat "$work/hugin.log"

output="$(find "$work" -maxdepth 1 -type f \( -name 'out.jpg' -o -name 'out.jpeg' \) -print -quit)"
[ -n "$output" ] || {
  echo '[FAIL] hugin_executor did not produce a JPEG' >&2
  find "$work" -maxdepth 1 -type f -printf '  %f %s bytes\n' >&2
  exit 1
}
[ "$(head -c 2 "$output" | od -An -tx1 | tr -d ' \n')" = "ffd8" ] || {
  echo "[FAIL] Output is not a JPEG: $output" >&2
  exit 1
}

projection="$(exiftool -s3 -XMP-GPano:ProjectionType "$output" 2>/dev/null || true)"
[ "$projection" = "equirectangular" ] || {
  echo "[FAIL] GPano metadata was not preserved in $output (got: ${projection:-missing})" >&2
  exit 1
}

echo "[OK] hugin_executor produced JPEG with GPano metadata: $output"
