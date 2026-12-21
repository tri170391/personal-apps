# Windows acceptance test plan

Run these on the target Windows 11 machine before calling the build production-ready.

1. Install a freshly downloaded GPano Windows release on a machine with no GPano runtime installed. Launch it and confirm no WSL, shell, terminal, or separate Hugin/ExifTool installation is opened.
2. Confirm the first launch downloads and verifies the runtime, shows progress, installs under `<GPano folder>\runtime\active`, and deletes the downloaded ZIP.
3. Launch again offline and confirm the installed runtime is reused without a download.
4. Copy the complete application folder to another location, launch it offline, and confirm the runtime and portable settings still work.
5. Verify the app package contains `runtime/runtime.json` and no Hugin or ExifTool binaries.
6. Add one TIFF; verify one output JPEG is created with the matching basename.
7. Verify the output has all seven required `XMP-GPano` tags using ExifTool.
8. Add multiple TIFFs; verify each gets its own Hugin job and no PTO contains more than one image entry.
9. Test paths containing spaces, Unicode characters, and long filenames.
10. Test an existing output; verify it is skipped, not overwritten.
11. Force an invalid PTO or missing engine executable; verify a visible failure and preserved `_failed` diagnostics.
12. Cancel during a Hugin run; verify the process tree is terminated and no partial JPEG appears in the output folder.
13. Set workers to 4 and threads/job to 12 on a 24-logical-processor machine; verify the effective thread count is clamped to 6/job.
14. Run a representative batch while monitoring RAM and sustained CPU clocks. Compare 1×24, 2×12 and 3×8 manually; do not infer optimal throughput from a synthetic benchmark.
15. Confirm JPEG preview rendering works for large output dimensions and does not load the original TIFFs into the UI.
16. Verify the generated PTO contains exactly one `#hugin_outputImageType jpg` and one `#hugin_outputJPEGQuality 90` directive; confirm Hugin emits JPEG directly and no conversion or metadata-copy step runs.
17. Verify a JPEG with an invalid GPano value (for example, a cropped area extending beyond the full panorama) is rejected, moved under `_failed`, and never published.
18. Place GPano Windows in a folder the current user cannot write to, launch it, and verify the UAC restart prompt. After approval, confirm the runtime installs beside the app and settings can be saved. Confirm declining UAC exits cleanly without falling back to `%LOCALAPPDATA%`.
