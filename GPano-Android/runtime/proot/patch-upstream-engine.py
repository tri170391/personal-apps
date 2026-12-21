#!/usr/bin/env python3
"""Apply the small host-build compatibility patch to oonid/pr's library module."""
from pathlib import Path
import sys

path = Path(sys.argv[1])
text = path.read_text()

old_plugins = '''plugins {
    id("com.android.library")
}'''
new_plugins = '''plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}'''
if old_plugins in text:
    text = text.replace(old_plugins, new_plugins, 1)
elif new_plugins not in text:
    raise SystemExit("Unexpected upstream proot-engine plugin block; refusing to patch")

if "compileSdk = 37" in text:
    text = text.replace("compileSdk = 37", "compileSdk = 35", 1)
elif "compileSdk = 35" not in text:
    raise SystemExit("Unexpected upstream compileSdk; refusing to patch")

path.write_text(text)
print("Patched upstream proot-engine for AIO's AGP 8.7.3 / Kotlin 2.0.21 / compileSdk 35 host")
