#!/usr/bin/env bash
set -Eeuo pipefail
shopt -s nullglob nocaseglob

# Colour only plain-text status/errors; the full-screen TUI has its own styling.
if [[ -t 1 && -z "${NO_COLOR:-}" && "${TERM:-dumb}" != "dumb" ]]; then
    C_RESET=$'\033[0m'
    C_GREEN=$'\033[1;32m'
    C_RED=$'\033[1;31m'
    C_YELLOW=$'\033[1;33m'
    C_CYAN=$'\033[1;36m'
    C_BLUE=$'\033[1;34m'
    C_DIM=$'\033[2m'
else
    C_RESET=''
    C_GREEN=''
    C_RED=''
    C_YELLOW=''
    C_CYAN=''
    C_BLUE=''
    C_DIM=''
fi

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
IN_DIR="$SCRIPT_DIR/in"
OUT_DIR="$SCRIPT_DIR/out"
TEMPLATE_PTO="$SCRIPT_DIR/template.pto"
FAILED_DIR="$SCRIPT_DIR/failed"

TUI_ACTIVE=0
IS_TERMUX=0
HAS_CHAFA=0
HAS_VIPS=0
JOBS=1
THREADS_PER_JOB=1
PREVIEW_LIMIT=2
PREVIEW_MAX_SIZE=960
RUN_DIR=""

leave_tui() {
    if [[ "$TUI_ACTIVE" -eq 1 ]]; then
        tput cnorm 2>/dev/null || true
        tput rmcup 2>/dev/null || true
        TUI_ACTIVE=0
    fi
}

cleanup() {
    leave_tui
    if [[ -n "$RUN_DIR" && -d "$RUN_DIR" ]]; then
        rm -rf -- "$RUN_DIR"
    fi
    if [[ "$IS_TERMUX" -eq 1 ]] && command -v termux-wake-unlock >/dev/null 2>&1; then
        termux-wake-unlock || true
    fi
}

trap cleanup EXIT

fail_job() {
    local file="$1" work_dir="$2" message="$3" details="${4:-}"
    local stamp dest
    stamp="$(date +%Y%m%d-%H%M%S)"
    mkdir -p "$FAILED_DIR"
    dest="$FAILED_DIR/${file%.*}-${stamp}"
    # Keep the complete per-photo work directory for diagnosis. This can be
    # large; remove the directory after inspecting it to reclaim the space.
    if [[ -d "$work_dir" ]]; then
        mv -- "$work_dir" "$dest"
    else
        mkdir -p "$dest"
    fi
    {
        printf 'Input: %s\n' "$file"
        printf 'Failure: %s\n' "$message"
        printf 'Details: %s\n' "$details"
        printf 'Preserved work directory: %s\n' "$dest"
        printf '\nExifTool metadata dump for files in this directory:\n'
        find "$dest" -maxdepth 1 -type f \( -iname '*.jpg' -o -iname '*.jpeg' -o -iname '*.tif' -o -iname '*.tiff' \) -print0 |
            while IFS= read -r -d '' f; do
                printf '\n===== %s =====\n' "${f##*/}"
                exiftool -a -G1 -s "$f" 2>&1 || true
            done
    } > "$dest/DIAGNOSTICS.txt"
    printf '%s\n' "$dest" > "$RUN_DIR/failure-path"
    printf '%s\n' "$message" > "$RUN_DIR/failure-message"
    : > "$RUN_DIR/FAILED"
}

process_one() {
    local index="$1" worker_id="$2"
    local src_path file base work_dir job_pto prefix hugin_log output output_ext
    local -a output_candidates=() required_gpano=() missing=()
    src_path="${files[$index]}"
    file="$(basename -- "$src_path")"
    base="${file%.*}"
    work_dir="$(mktemp -d "$RUN_DIR/work-${worker_id}-${index}.XXXXXX")"
    printf '%s\n' "$file" > "$RUN_DIR/worker-${worker_id}.status"
    job_pto="$work_dir/job.pto"
    prefix="$work_dir/$base"

    if ! awk '
        BEGIN { image_count = 0; invalid = 0 }
        /^i[[:space:]]/ {
            image_count++
            if ($0 !~ /n"[^"]*"/) invalid = 1
            else sub(/n"[^"]*"/, "n\"input.tif\"")
        }
        { print }
        END {
            if (image_count != 1 || invalid) {
                printf "Expected exactly one PTO image entry with a quoted n\"...\" filename (found %d).\n", image_count > "/dev/stderr"
                exit 2
            }
        }
    ' "$TEMPLATE_PTO" > "$job_pto"; then
        fail_job "$file" "$work_dir" "Invalid template PTO" "Expected exactly one image entry with a quoted filename."
        return 1
    fi

    # Symlink the original TIFF rather than copying the full file into scratch.
    # Use an absolute source path so Hugin resolves it from the worker directory.
    if ! ln -s -- "$src_path" "$work_dir/input.tif"; then
        fail_job "$file" "$work_dir" "Could not stage input TIFF" "ln -s failed for $src_path"
        return 1
    fi

    if ! hugin_log="$(hugin_executor -s -t "$THREADS_PER_JOB" -p "$prefix" "$job_pto" 2>&1)"; then
        printf '%s\n' "$hugin_log" > "$work_dir/hugin.log"
        fail_job "$file" "$work_dir" "Full Hugin stitching failed" "$hugin_log"
        return 1
    fi
    printf '%s\n' "$hugin_log" > "$work_dir/hugin.log"

    for candidate in "$work_dir/$base".*; do
        [[ -f "$candidate" ]] || continue
        [[ "${candidate##*/}" == "$base".* ]] && output_candidates+=("$candidate")
    done
    if (( ${#output_candidates[@]} != 1 )); then
        fail_job "$file" "$work_dir" "Could not identify one final Hugin output" "Found ${#output_candidates[@]} candidates: ${output_candidates[*]:-none}"
        return 1
    fi

    output="${work_dir}/${base}.jpg"
    hugin_output="${output_candidates[0]}"
    output_ext="${hugin_output##*.}"
    output_ext="${output_ext,,}"
    case "$output_ext" in
        jpg|jpeg)
            if [[ "$hugin_output" != "$output" ]]; then cp -- "$hugin_output" "$output"; fi
            ;;
        tif|tiff)
            if ! command -v vips >/dev/null 2>&1; then
                fail_job "$file" "$work_dir" "Hugin produced TIFF but vips is unavailable" "$hugin_output"
                return 1
            fi
            if ! vips copy "$hugin_output" "$output[Q=90]"; then
                fail_job "$file" "$work_dir" "TIFF-to-JPEG conversion failed" "$hugin_output"
                return 1
            fi
            # Copy all XMP namespaces rather than relying on the generic XMP group.
            if ! exiftool -overwrite_original -TagsFromFile "$hugin_output" '-XMP:All' '-XMP-GPano:All' "$output" >/dev/null 2>&1; then
                fail_job "$file" "$work_dir" "Could not copy XMP metadata to JPEG" "$hugin_output"
                return 1
            fi
            ;;
        *)
            fail_job "$file" "$work_dir" "Unsupported Hugin output format" "$hugin_output"
            return 1
            ;;
    esac

    if [[ ! -s "$output" ]]; then
        fail_job "$file" "$work_dir" "Final JPEG is missing or empty" "$output"
        return 1
    fi

    required_gpano=(ProjectionType FullPanoWidthPixels FullPanoHeightPixels CroppedAreaImageWidthPixels CroppedAreaImageHeightPixels CroppedAreaLeftPixels CroppedAreaTopPixels)
    for tag in "${required_gpano[@]}"; do
        value="$(exiftool -s3 "-XMP-GPano:$tag" "$output" 2>/dev/null || true)"
        [[ -n "$value" ]] || missing+=("$tag")
    done
    if (( ${#missing[@]} > 0 )); then
        # Capture separate dumps so it's clear whether tags were absent in
        # Hugin's output or lost during TIFF-to-JPEG conversion.
        {
            printf 'Missing GPano tags in final JPEG: %s\n\n' "${missing[*]}"
            printf 'Hugin output: %s\nFinal JPEG: %s\n\n' "$hugin_output" "$output"
            printf '%s\n' '--- GPano/XMP tags in Hugin output ---'
            exiftool -a -G1 -s -XMP "$hugin_output" 2>&1 || true
            printf '%s\n' '--- GPano/XMP tags in final JPEG ---'
            exiftool -a -G1 -s -XMP "$output" 2>&1 || true
        } > "$work_dir/gpano-diagnostic.txt"
        fail_job "$file" "$work_dir" "Final JPEG is missing required GPano metadata" "${missing[*]}"
        return 1
    fi

    if ! mv -- "$output" "$OUT_DIR/${base}.jpg"; then
        fail_job "$file" "$work_dir" "Could not move validated JPEG into out/" "$OUT_DIR/${base}.jpg"
        return 1
    fi
    rm -rf -- "$work_dir"
    : > "$RUN_DIR/done-${index}"
    printf '%s\n' "$file" > "$RUN_DIR/worker-${worker_id}.status"

    # Append this completion to the FIFO preview queue. The queue lock makes
    # completion ordering safe when multiple workers finish at nearly the same time.
    local preview_tmp="$RUN_DIR/preview-${index}.tmp.jpg"
    local preview_file="$RUN_DIR/preview-${index}.jpg"
    if [[ "$HAS_VIPS" -eq 1 ]] && vipsthumbnail "$OUT_DIR/${base}.jpg" -s "$PREVIEW_MAX_SIZE" -o "$preview_tmp[Q=88]" 2>/dev/null; then
        mv -f -- "$preview_tmp" "$preview_file"
    else
        rm -f -- "$preview_tmp"
        ln -s -- "$OUT_DIR/${base}.jpg" "$preview_file"
    fi
    exec 8>"$RUN_DIR/preview.lock"
    flock -x 8
    printf '%s\n' "$index" >> "$RUN_DIR/preview-queue" 
    tail -n "$PREVIEW_LIMIT" "$RUN_DIR/preview-queue" > "$RUN_DIR/preview-queue.tmp"
    mv -f -- "$RUN_DIR/preview-queue.tmp" "$RUN_DIR/preview-queue"
    flock -u 8
    exec 8>&-
    return 0
}

worker_loop() {
    local worker_id="$1" idx
    while [[ ! -e "$RUN_DIR/FAILED" ]]; do
        # Claim one queue item atomically. flock is provided by util-linux.
        exec 9>"$RUN_DIR/queue.lock"
        flock -x 9
        idx="$(<"$RUN_DIR/next-index")"
        if (( idx >= total )); then
            flock -u 9
            exec 9>&-
            break
        fi
        printf '%s' "$((idx + 1))" > "$RUN_DIR/next-index"
        flock -u 9
        exec 9>&-
        process_one "$idx" "$worker_id" || return 1
    done
    rm -f -- "$RUN_DIR/worker-${worker_id}.status"
}

# Validate dependencies and inputs before starting workers.
for tool in hugin_executor exiftool flock; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        printf '%s[ERROR]%s Missing required command: %s. Run ./setup.sh first.\n' "$C_RED" "$C_RESET" "$tool" >&2
        exit 1
    fi
done
[[ -f "$TEMPLATE_PTO" ]] || { printf '%s[ERROR]%s Missing PTO template: %s\n' "$C_RED" "$C_RESET" "$TEMPLATE_PTO" >&2; exit 1; }
[[ -d "$IN_DIR" ]] || { printf '%s[ERROR]%s Input folder does not exist: %s\n' "$C_RED" "$C_RESET" "$IN_DIR" >&2; exit 1; }
mkdir -p "$OUT_DIR"

files=()
skipped=0
for src_path in "$IN_DIR"/*.tif; do
    file="$(basename -- "$src_path")"
    base="${file%.*}"
    if [[ -f "$OUT_DIR/${base}.jpg" ]]; then skipped=$((skipped + 1)); else files+=("$src_path"); fi
done
total=${#files[@]}
if (( total == 0 )); then printf '%s[ OK ]%s Nothing to process (skipped %d existing JPEG(s) in out/).\n' "$C_GREEN" "$C_RESET" "$skipped"; exit 0; fi

cpu_count="$(nproc 2>/dev/null || printf '4')"
(( cpu_count < 1 )) && cpu_count=1
if [[ -n "${TERMUX_VERSION:-}" || -d /data/data/com.termux ]]; then
    IS_TERMUX=1
    export OMP_WAIT_POLICY=PASSIVE
    default_jobs=1
    default_threads=$(( cpu_count < 6 ? cpu_count : 6 ))
    command -v termux-wake-lock >/dev/null 2>&1 && termux-wake-lock || true
else
    # Conservative WSL2 default: two independent Hugin jobs, sharing available CPUs.
    default_jobs=$(( cpu_count >= 8 ? 2 : 1 ))
    default_threads=$(( cpu_count / default_jobs ))
    (( default_threads < 1 )) && default_threads=1
fi
JOBS="${HUGIN_JOBS:-$default_jobs}"
THREADS_PER_JOB="${HUGIN_THREADS_PER_JOB:-$default_threads}"
[[ "$JOBS" =~ ^[1-9][0-9]*$ ]] || { printf 'HUGIN_JOBS must be a positive integer.\n' >&2; exit 1; }
[[ "$THREADS_PER_JOB" =~ ^[1-9][0-9]*$ ]] || { printf 'HUGIN_THREADS_PER_JOB must be a positive integer.\n' >&2; exit 1; }
(( JOBS > total )) && JOBS=$total

BASE_TMP="${HUGIN_TMP_BASE:-${TMPDIR:-/tmp}}"
[[ -d "$BASE_TMP" && -w "$BASE_TMP" ]] || { printf 'Temporary directory is not writable: %s\n' "$BASE_TMP" >&2; exit 1; }
RUN_DIR="$(mktemp -d "$BASE_TMP/hugin_gpano_run.XXXXXX")"
printf '0' > "$RUN_DIR/next-index"

command -v chafa >/dev/null 2>&1 && HAS_CHAFA=1
command -v vipsthumbnail >/dev/null 2>&1 && HAS_VIPS=1
if [[ "$HAS_VIPS" -eq 1 ]]; then
    PREVIEW_SOURCE_LABEL="${PREVIEW_MAX_SIZE}px max"
else
    PREVIEW_SOURCE_LABEL="original size (vips unavailable)"
fi
start_all=$(date +%s)

if [[ -t 1 ]] && tput smcup 2>/dev/null; then
    TUI_ACTIVE=1
    tput civis 2>/dev/null || true
    printf '\033[2J\033[H'
fi

# Render two cached terminal-image panels. Chafa writes directly to the
# terminal so pixel protocols (including Sixel) are not corrupted by capture.
# Windows Terminal supports Sixel; prefer it in WSL when this Chafa build has
# Sixel support. Other terminals retain Chafa's automatic protocol detection.
CHAFA_PROBE_ARGS=()
CHAFA_FORMAT_ARGS=()
CHAFA_RENDER_LABEL="auto"
if [[ "$HAS_CHAFA" -eq 1 ]]; then
    CHAFA_HELP="$(chafa --help 2>&1 || true)"
    CHAFA_VERSION_INFO="$(chafa --version 2>&1 || true)"
    if grep -q -- '--probe' <<< "$CHAFA_HELP"; then
        CHAFA_PROBE_ARGS=(--probe=on)
    fi
    if [[ -n "${WSL_DISTRO_NAME:-}" ]] && grep -qi 'sixel' <<< "$CHAFA_VERSION_INFO"; then
        CHAFA_FORMAT_ARGS=(--format=sixels)
        CHAFA_RENDER_LABEL="Sixel"
    fi
fi

render_preview_pair() {
    local left_idx="$1" right_idx="$2" first_row="$3" pane_w="$4" pane_h="$5"
    local left_path="" right_path="" left_name="Waiting for photo" right_name="Waiting for photo"
    local cols margin=2 gap left_col right_col
    cols=$(tput cols 2>/dev/null || printf '80')
    gap=$((2 + cols % 2))
    left_col=$((margin + 1))
    right_col=$((left_col + pane_w + gap))

    if [[ "$left_idx" =~ ^[0-9]+$ ]]; then
        left_path="$RUN_DIR/preview-${left_idx}.jpg"
        left_name="$(basename -- "${files[$left_idx]}")"
        [[ -e "$left_path" ]] || left_path=""
    fi
    if [[ "$right_idx" =~ ^[0-9]+$ ]]; then
        right_path="$RUN_DIR/preview-${right_idx}.jpg"
        right_name="$(basename -- "${files[$right_idx]}")"
        [[ -e "$right_path" ]] || right_path=""
    fi

    # Clear only this preview area; preserve the progress header above it.
    printf '\033[%d;1H\033[J' "$((first_row - 1))"
    printf '\033[%d;%dH%-*.*s' "$((first_row - 1))" "$left_col" "$pane_w" "$pane_w" "$left_name"
    printf '\033[%d;%dH%-*.*s' "$((first_row - 1))" "$right_col" "$pane_w" "$pane_w" "$right_name"

    # Write Chafa output directly to the terminal. Capturing it in Bash arrays
    # breaks pixel protocols (Sixel/Kitty/iTerm2) and can corrupt placement.
    # The selected format is explicit Sixel in supported WSL builds; otherwise
    # Chafa chooses the best supported graphics protocol automatically.
    if [[ -n "$left_path" ]]; then
        printf '\033[%d;%dH' "$first_row" "$left_col"
        chafa "${CHAFA_PROBE_ARGS[@]}" "${CHAFA_FORMAT_ARGS[@]}" --relative=on --size="${pane_w}x${pane_h}" "$left_path" || true
    fi
    if [[ -n "$right_path" ]]; then
        printf '\033[%d;%dH' "$first_row" "$right_col"
        chafa "${CHAFA_PROBE_ARGS[@]}" "${CHAFA_FORMAT_ARGS[@]}" --relative=on --size="${pane_w}x${pane_h}" "$right_path" || true
    fi
}
preview_signature=""
render_current_previews() {
    local cols lines pane_w pane_h left_idx="" right_idx=""
    local -a queued=()
    [[ -s "$RUN_DIR/preview-queue" ]] && mapfile -t queued < "$RUN_DIR/preview-queue"
    (( ${#queued[@]} > 0 )) && left_idx="${queued[0]}"
    (( ${#queued[@]} > 1 )) && right_idx="${queued[1]}"
    # Keep the newest photo in the right-hand panel when only one has finished.
    if (( ${#queued[@]} == 1 )); then right_idx="${queued[0]}"; left_idx=""; fi
    cols=$(tput cols 2>/dev/null || printf '80')
    lines=$(tput lines 2>/dev/null || printf '24')
    (( cols < 24 )) && cols=24
    pane_w=$(( (cols - 4 - 2 - cols % 2) / 2 ))
    pane_h=$(( lines - 9 ))
    (( pane_h < 2 )) && pane_h=2
    # Clear only the preview region. This removes remnants when the terminal
    # is resized or a new preview has fewer rows/columns than the previous one,
    # without touching the status header or reintroducing full-screen flicker.
    printf '\033[6;1H\033[J'
    # A strong equals-sign divider is visually distinct from the # / - progress bar.
    printf '\033[6;1H\033[2K'
    printf '%s' "$C_CYAN"
    printf '%*s' "$cols" '' | tr ' ' '='
    printf '%s' "$C_RESET"
    if [[ "$HAS_CHAFA" -eq 1 ]]; then
        render_preview_pair "$left_idx" "$right_idx" 8 "$pane_w" "$pane_h"
    else
        printf '\033[8;1HInstall chafa for terminal image previews.\033[J'
    fi
}

draw_ui() {
    [[ "$TUI_ACTIVE" -eq 1 ]] || return 0
    local done_count elapsed pct cols bar_w filled empty bar pad eta active signature
    done_count=$(find "$RUN_DIR" -maxdepth 1 -name 'done-*' | wc -l)
    elapsed=$(( $(date +%s) - start_all ))
    pct=$(( done_count * 100 / total ))

    cols=$(tput cols 2>/dev/null || printf '80')
    [[ "$cols" =~ ^[0-9]+$ ]] || cols=80
    (( cols < 10 )) && cols=10
    bar_w=$(( cols - 8 ))
    (( bar_w < 1 )) && bar_w=1
    filled=$(( pct * bar_w / 100 )); empty=$(( bar_w - filled ))
    printf -v bar '%*s' "$filled" ''; bar=${bar// /#}
    printf -v pad '%*s' "$empty" ''; pad=${pad// /-}
    eta='--'
    (( done_count > 0 )) && eta="$(( elapsed * (total - done_count) / done_count ))s"
    active=''
    for status in "$RUN_DIR"/worker-*.status; do
        [[ -f "$status" ]] || continue
        active+="$(<"$status")  "
    done

    # Update only the status header. Do not clear or repaint the
    # image area on the one-second progress tick: that was the main flicker.
    printf '\033[1;1H\033[2K%s HUGIN GPANO BATCH%s | %sFull Hugin%s | Jobs: %s x %s threads | Skipped: %s' "$C_CYAN" "$C_RESET" "$C_BLUE" "$C_RESET" "$JOBS" "$THREADS_PER_JOB" "$skipped"
    printf '\033[2;1H\033[2K %s[%s%s%s]%s %3d%%' "$C_GREEN" "$bar" "$C_DIM" "$pad" "$C_RESET" "$pct"
    printf '\033[3;1H\033[2K %sCompleted:%s %d/%d | %sElapsed:%s %ds | %sETA:%s %s' "$C_CYAN" "$C_RESET" "$done_count" "$total" "$C_CYAN" "$C_RESET" "$elapsed" "$C_CYAN" "$C_RESET" "$eta"
    printf '\033[4;1H\033[2K %sActive:%s %.*s' "$C_CYAN" "$C_RESET" "$cols" "${active:-waiting}"
    if [[ "$HAS_CHAFA" -eq 1 ]]; then
        preview_status="Preview: source ${PREVIEW_SOURCE_LABEL} | Chafa ${CHAFA_RENDER_LABEL} | TERM=${TERM:-unknown} | colors=$(tput colors 2>/dev/null || printf '?')"
    else
        preview_status="Preview: source ${PREVIEW_SOURCE_LABEL} | unavailable (Chafa not installed)"
    fi
    printf '\033[5;1H\033[2K %sPreview:%s %.*s' "$C_CYAN" "$C_RESET" "$((cols - 10))" "${preview_status#Preview: }"
    if [[ -e "$RUN_DIR/FAILED" ]]; then
        printf '%s Failed: %s%s' "$C_RED" "$(<"$RUN_DIR/failure-message")" "$C_RESET"
        [[ -f "$RUN_DIR/failure-path" ]] && printf ' | Diagnostics: %s' "$(<"$RUN_DIR/failure-path")"
    fi

    signature="$(cat "$RUN_DIR/preview-queue" 2>/dev/null || true)|$(tput cols 2>/dev/null || true)|$(tput lines 2>/dev/null || true)"
    if [[ "$signature" != "$preview_signature" ]]; then
        render_current_previews
        preview_signature="$signature"
    fi
}

pids=()
for ((w=1; w<=JOBS; w++)); do
    ( worker_loop "$w" ) &
    pids+=("$!")
done

while :; do
    draw_ui
    running="$(jobs -pr)"
    [[ -z "$running" ]] && break
    sleep 1
done

worker_failed=0
for pid in "${pids[@]}"; do wait "$pid" || worker_failed=1; done
leave_tui

# Re-display the latest two completed photos side by side after restoring the
# terminal. Size is fitted to the available terminal width and height.
if [[ -s "$RUN_DIR/preview-queue" && "$HAS_CHAFA" -eq 1 && -t 1 ]]; then
    local_preview_cols="$(tput cols 2>/dev/null || printf '80')"
    local_preview_lines="$(tput lines 2>/dev/null || printf '24')"
    local_preview_w=$(( (local_preview_cols - 4 - 2 - local_preview_cols % 2) / 2 ))
    local_preview_h=$(( local_preview_lines - 5 ))
    (( local_preview_h < 2 )) && local_preview_h=2
    mapfile -t final_previews < "$RUN_DIR/preview-queue"
    final_left=""
    final_right=""
    (( ${#final_previews[@]} > 0 )) && final_left="${final_previews[0]}"
    (( ${#final_previews[@]} > 1 )) && final_right="${final_previews[1]}"
    if (( ${#final_previews[@]} == 1 )); then final_left=""; final_right="${final_previews[0]}"; fi
    printf '\033[3;1H\033[J'
    render_preview_pair "$final_left" "$final_right" 3 "$local_preview_w" "$local_preview_h"
    printf '\n'
fi

if [[ -e "$RUN_DIR/FAILED" || "$worker_failed" -ne 0 ]]; then
    printf '\n%s[ERROR]%s Batch stopped after a worker failure.\n' "$C_RED" "$C_RESET" >&2
    [[ -f "$RUN_DIR/failure-message" ]] && printf 'Reason: %s\n' "$(<"$RUN_DIR/failure-message")" >&2
    [[ -f "$RUN_DIR/failure-path" ]] && printf 'Diagnostics: %s/DIAGNOSTICS.txt\n' "$(<"$RUN_DIR/failure-path")" >&2
    printf 'No unvalidated image was copied to out/. Other workers already in progress may have completed.\n' >&2
    exit 1
fi

printf '\n%s[ OK ]%s Completed %d photo(s); skipped %d existing output(s).\n' "$C_GREEN" "$C_RESET" "$total" "$skipped"
printf 'Configuration: %d worker(s), %d Hugin thread(s) per worker. Override with HUGIN_JOBS and HUGIN_THREADS_PER_JOB.\n' "$JOBS" "$THREADS_PER_JOB"
if [[ -t 0 ]]; then read -r -p 'Press Enter to exit. '; fi
