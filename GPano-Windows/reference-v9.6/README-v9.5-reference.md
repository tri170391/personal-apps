# Hugin GPano Batch Remapper v9.5 (WSL2 + Termux)

Batch-remap independent single-photo TIFF files with Hugin's **full native stitching pipeline**. Every input TIFF is processed separately using the included one-image `template.pto`; images are never combined with one another.

## How it works

For each `in/*.tif` file, the script:

1. Copies `template.pto` into a fresh per-photo working directory.
2. Rewrites the template's single image entry to `input.tif`, regardless of the filename originally written in the template.
3. Symlinks the source TIFF as `input.tif` rather than making another full-size copy.
4. Runs `hugin_executor --stitching` on that one-image PTO.
5. Detects Hugin's final output by its exact output prefix, without assuming a particular extension.
6. If Hugin produced TIFF, converts it to JPEG at quality 90 and copies its XMP metadata to the JPEG. If Hugin already produced JPEG, it uses that directly.
7. Validates the seven required GPano XMP fields before publishing the JPEG.
8. Moves the validated JPEG to `out/` using the input photo's basename.

For example, `in/photo_01.tif` becomes `out/photo_01.jpg`. Existing output JPEGs are skipped. Each photo gets an isolated temporary directory, so parallel jobs cannot share or overwrite Hugin intermediates.

## Parallel processing and platform defaults

The script uses a small worker pool. Each worker runs a separate full Hugin job; a photo is never split across workers.

- **WSL2/Linux:** defaults to two concurrent Hugin jobs when at least eight logical CPUs are visible, otherwise one. Available CPUs are divided between jobs.
- **Termux/proot:** defaults to one job and up to six Hugin threads, with `OMP_WAIT_POLICY=PASSIVE` and `termux-wake-lock` when available. This is deliberately conservative for mobile thermals.
- The defaults are starting points, not measured optimal settings for every machine. Override them per run, for example:

  ```bash
  HUGIN_JOBS=2 HUGIN_THREADS_PER_JOB=12 ./remap_tui.sh
  ```

- `HUGIN_TMP_BASE=/path/to/scratch` selects the temporary filesystem. The default is `${TMPDIR:-/tmp}`. The source TIFF is symlinked, so it is not copied into scratch.

The TUI reports aggregate progress and the filenames currently being processed. If one worker fails, no new photos are scheduled; already-running workers are allowed to finish their current photo.

## Failure diagnostics

A failed photo's complete temporary working directory is moved into `failed/<photo>-<timestamp>/`. This preserves the Hugin log, any generated intermediate/final files, and metadata diagnostics. For a GPano validation failure, `gpano-diagnostic.txt` compares the XMP in Hugin's output with the XMP in the final JPEG. `DIAGNOSTICS.txt` also contains ExifTool metadata dumps.

The script does not publish an output that fails validation. Inspect the preserved directory before deleting it; Hugin intermediates can be large. Successful jobs' temporary directories are removed automatically.

## Template requirements

The included `template.pto` is a **single-image remapping template**, not a multi-image panorama project. It controls the input lens/projection parameters, output projection, dimensions, field of view and crop.

To change the remapping geometry, replace `template.pto` with another compatible single-image PTO. The template's original image filename can be anything: for each run, the script changes only the image filename in its temporary copy to `input.tif`, then symlinks the current source photo under that name. The original template is never modified, and no manual filename editing or Bash geometry changes are needed. The PTO must contain exactly one image entry with a quoted `n"..."` filename.

## Quick start

1. Extract the ZIP into its working directory.
2. **Windows / WSL2:** double-click `setup_windows.bat` to run `setup.sh` in your default WSL2 distribution. It translates the project folder path for WSL and keeps the setup window open so you can read the result. You may be prompted for your Ubuntu `sudo` password.
3. **Termux / proot-distro:** run `./setup.sh` from the Ubuntu shell once.
4. Put independent source `.tif` photos into `in/`.
5. Run `./remap_tui.sh` in Ubuntu, or double-click `run_remap.bat` on Windows to launch it through WSL2.
6. Find the resulting JPEGs in `out/`.

## Dependencies

`setup.sh` installs Hugin tools, ExifTool, the libvips tools, ncurses utilities and `flock` support (`util-linux`) through apt. It removes Ubuntu's apt-managed `chafa` package if present, then ensures upstream Chafa 1.18.3 or newer, so there is only one Chafa implementation in the normal PATH. On WSL2 Ubuntu `amd64` (Linux, not native Windows), it downloads the upstream prebuilt Linux x86_64 archive and installs the executable into `/usr/local/bin`. On Ubuntu under Termux/proot `arm64`, it installs the required build toolchain (`gcc`, `make`, `pkg-config`) and development headers (`libglib2.0-dev`, `libfreetype6-dev`), verifies the compiler and pkg-config modules, then builds the upstream source release into `/usr/local` only when needed; subsequent setup runs reuse the installed version rather than rebuilding. If Ubuntu's Chafa package is installed, setup purges that package before selecting or installing the upstream version. It does not run `autoremove` or remove unrelated packages. No third-party apt repository is added. This avoids mixing packages from another Ubuntu release.

## Notes

- There is exactly one execution mode: **full native Hugin stitching**. There is no custom `nona_only.executor` fast path.
- Each TIFF is its own photo and gets a separate Hugin invocation and output JPEG.
- GPU processing is not enabled by this script.
- The script validates the GPano fields explicitly and preserves failed work for diagnosis rather than assuming a missing-metadata error is a global Hugin preference problem.
- Package-level syntax and archive checks do not constitute an end-to-end Hugin image-processing test. Test on the target WSL2 and Termux installations.
### Progress display

The progress bar occupies its own terminal-width line. Completed count, elapsed time, and ETA are displayed separately so the elapsed-time text cannot push the bar past the terminal edge.

### Preview behavior

The TUI keeps a fixed pair of the two most recently completed photos, side by side. The panels are centered with matching two-column outer margins and a two-column center gap, so the layout is balanced. Each preview uses the maximum width available after those margins and as much available height as the terminal allows. A full-width `=` divider separates the preview area from the status/progress display; it is visually distinct from the `#` / `-` progress bar. The same two-up layout is shown again after the TUI exits. Install `chafa` for terminal image previews; `vipsthumbnail` is used when available to make compact previews.

The display avoids full-screen refreshes on the one-second progress tick: only the status rows are updated. The preview panels are rendered again only when a new photo completes (or the terminal dimensions change), which substantially reduces flicker compared with repainting the images on every progress update.

### v7.8 display cleanup

- Clears only the preview area before redrawing, removing stale rows and columns after terminal resizing or when a new preview is smaller.
- Leaves the progress/status header intact to avoid full-screen flicker.

### v7.9 adaptive photo previews

- Chafa writes directly to the terminal so pixel graphics protocols are not captured as text.
- Chafa automatically selects a supported image protocol (iTerm2, Kitty or Sixel) where detected, otherwise it falls back to coloured terminal symbols.
- Newer Chafa builds supporting `--probe` actively probe terminal capabilities; older builds use their built-in terminal detection.
- The two-panel layout, resize cleanup and progress header remain unchanged.

### v8.1 adaptive preview quality

- Preview thumbnail source resolution increased from 480px to 960px maximum dimension, with JPEG quality raised from 75 to 88 for sharper pixel-graphics output.
- Chafa's normal automatic output selection and default optimization are retained.
- In symbol/text mode, the rendered output remains constrained to the terminal cell grid, so the larger source does not expand the character preview or materially increase its displayed detail.
- Only temporary preview thumbnails change; stitched JPEG outputs and GPano metadata are unaffected.

### v8.2 capability status

- Adds a compact preview status line showing the preview source size (`960px max` when `vipsthumbnail` is available, otherwise the original output size), Chafa availability, terminal `$TERM`, and reported colour count. Chafa still chooses the graphics protocol automatically, with symbol fallback.
- The line deliberately reports the detection strategy rather than claiming a specific selected protocol: Chafa's CLI documents automatic protocol selection and active probing, but does not expose a stable machine-readable field for the final selected protocol.


### v8.4 preview rendering

- Removed the blank header row between the active-file list and preview status; the separator and preview area move up one row.
- In WSL, if the installed Chafa build advertises Sixel support, the preview renderer explicitly selects Sixel for Windows Terminal instead of relying on automatic detection. The status line reports `Chafa Sixel` when this path is selected; otherwise it reports `Chafa auto`.
- Other environments continue using Chafa automatic format selection.
- The preview source thumbnail remains capped at 960 px maximum dimension; this is separate from the terminal's displayed pixel area.

### v8.6 Chafa installation by architecture

- Ubuntu 24.04 Noble's archive package is Chafa 1.14.0, which lacks the later active terminal-probing improvements and Sixel quality fixes.
- Setup now checks the installed version and builds upstream Chafa 1.18.3 into `/usr/local` when necessary. Versions newer than 1.18.3 are left untouched.
- This is architecture-independent source installation, so the same setup path is used on WSL2 (`amd64`) and Ubuntu in Termux/proot (`arm64`).
- Setup purges Ubuntu's apt-managed `chafa` package if installed, avoiding competing versions in PATH. It does not run `autoremove` or remove unrelated packages. The upstream build is installed into `/usr/local`; if a suitable upstream version is already installed, it is reused.
- The build uses the official Chafa release tarball and installs the required compiler, GLib and FreeType development prerequisites through apt.


### v8.9 Windows one-click setup

- Adds `setup_windows.bat` and `setup_windows.ps1` for Windows users. The PowerShell helper enumerates installed WSL distributions, prefers `Ubuntu-24.04`, otherwise selects the first installed Ubuntu distribution, translates the project path inside that distro, and runs `setup.sh`.
- The launcher reports missing WSL/Ubuntu installations and path-translation errors, displays the setup exit status, and pauses so the result remains visible.
- The Linux `setup.sh` remains the single source of installation logic; the Windows launcher does not duplicate package or Chafa installation commands.


### v9.0 Windows setup launcher fix

- Replaces the fragile default-distro path translation with a PowerShell helper that enumerates installed WSL distributions.
- Prefers `Ubuntu-24.04`; otherwise selects the first installed distribution whose name begins with `Ubuntu`.
- Runs `wslpath` inside the selected distro and invokes `setup.sh` there, rather than assuming the default WSL distribution is Ubuntu.
- Reports the installed distributions when no Ubuntu distro is found.


### v9.1 Windows PowerShell path fix

- Fixes a PowerShell parameter-set error in `setup_windows.ps1`: `Split-Path -LiteralPath ... -Parent` is not a valid parameter combination.
- Uses the built-in `$PSScriptRoot` to locate the project directory, with a compatible `Split-Path -Path ... -Parent` fallback.
- No changes to Linux setup, Chafa installation, or remapping behaviour.


## v9.3 installer fix

The WSL2 x86_64 Chafa installer now extracts the complete official static archive and locates the executable by name, rather than assuming a fixed path inside the tarball. If the executable is not found, setup prints the archive's first 40 entries to make diagnosis straightforward.


### Coloured console output (v9.4)

Installer and non-TUI status messages use colour-coded `[INFO]`, `[NOTE]`, `[ OK ]`, and `[ERROR]` labels when connected to an interactive terminal. Colour is automatically disabled for redirected output, `TERM=dumb`, or when `NO_COLOR` is set. The full-screen progress TUI also uses colour accents: cyan section labels and title, green completed progress, dim unfinished progress, and a cyan preview divider. Colours are disabled with `NO_COLOR` or `TERM=dumb`.


### v9.6 ARM64 Chafa build prerequisites

- Makes the ARM64 source-build prerequisites explicit in `setup.sh`: `build-essential` (provides GCC and Make), `pkg-config`, `libglib2.0-dev`, and `libfreetype6-dev`.
- Checks that `gcc`, `make`, and `pkg-config` are available after installation, and that `glib-2.0` and `freetype2` are discoverable through pkg-config before configuring Chafa.
- These are the required build dependencies for the upstream release tarball and its command-line tool; optional image-format development libraries and documentation toolchains are not installed.
- The AMD64 prebuilt-binary route does not install the compiler toolchain.

## v10.0 cross-platform application architecture scaffold

The `app/` directory contains the first minimalist Flutter UI shell (Windows + Android), focused on output previews rather than input thumbnails. The `controller/` directory contains a platform-neutral Rust CPU scheduling policy with unit tests. The `protocol/` directory defines the versioned JSONL command/event contract between the UI and native processing engine. `docs/IMPLEMENTATION_STATUS.md` distinguishes implemented scaffolding from remaining integration work.

This is an architecture starter, not yet a functional replacement for the CLI: file selection, real output previews, native engine integration, Hugin packaging and runtime telemetry are not implemented. The existing Bash remapper remains in the archive as the known-good processing reference. GPU acceleration is intentionally excluded.
