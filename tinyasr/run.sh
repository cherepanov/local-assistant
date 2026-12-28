#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
image="${IMAGE:-tinyasr}"

docker build --network=host -t "$image" "$here"

uid="$(id -u)"
pulse="/run/user/${uid}/pulse/native"
if [[ "${1:-}" == "--serve" ]]; then
  args=(--rm --init --network host)
else
  args=(--rm -it --init --device /dev/snd --group-add audio --network host)
fi

if [[ -S "$pulse" ]]; then
  args+=(-e "PULSE_SERVER=unix:${pulse}" -v "${pulse}:${pulse}")
fi
if [[ -n "${TINYASR_LANG:-}" ]]; then
  args+=(-e "TINYASR_LANG=${TINYASR_LANG}")
fi
if [[ -n "${TINYASR_THREADS:-}" ]]; then
  args+=(-e "TINYASR_THREADS=${TINYASR_THREADS}")
fi
if [[ -n "${LLAMA_URL:-}" ]]; then
  args+=(-e "LLAMA_URL=${LLAMA_URL}")
fi
if [[ -n "${LLAMA_MODEL:-}" ]]; then
  args+=(-e "LLAMA_MODEL=${LLAMA_MODEL}")
fi
run_args=()
for arg in "$@"; do
  if [[ -f "$arg" ]]; then
    abs="$(realpath "$arg")"
    args+=(-v "${abs}:${abs}:ro")
    run_args+=("$abs")
  else
    run_args+=("$arg")
  fi
done

exec docker run "${args[@]}" "$image" "${run_args[@]}"
