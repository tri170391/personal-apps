#!/bin/bash
set -u
fail=0
check() {
    local name="$1"; shift
    if command -v "$name" >/dev/null 2>&1; then
        printf '[OK] %-18s %s\n' "$name" "$(command -v "$name")"
    else
        printf '[FAIL] %-18s not found\n' "$name"
        fail=1
    fi
}
check bash
check hugin_executor
check nona
check enblend
check awk
check grep
check sed
check mktemp
check setsid
check exiftool

printf '\n--- versions ---\n'
hugin_executor --help >/tmp/aio-hugin-help.txt 2>&1 || true
head -n 3 /tmp/aio-hugin-help.txt
nona --help >/tmp/aio-nona-help.txt 2>&1 || true
head -n 2 /tmp/aio-nona-help.txt
enblend --version 2>&1 | head -n 2 || fail=1
exiftool -ver 2>&1 | head -n 1 || fail=1

printf '\n--- PTO template ---\n'
if grep -Fq '#hugin_outputImageType jpg' /opt/aio-gpano/template.pto && grep -Fq '#hugin_outputJPEGQuality 90' /opt/aio-gpano/template.pto; then
    echo '[OK] JPEG output configuration present (quality 90)'
else
    echo '[FAIL] expected Hugin JPEG directives missing'
    fail=1
fi

printf '\n--- image codecs ---\n'
ldconfig -p 2>/dev/null | grep -E 'lib(tiff|jpeg)' | head -n 8 || true

exit "$fail"
