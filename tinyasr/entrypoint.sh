#!/usr/bin/env bash
set -euo pipefail

setup_audio() {
  local pulse_path=""
  if [[ "${PULSE_SERVER:-}" == unix:* ]]; then
    pulse_path="${PULSE_SERVER#unix:}"
  fi
  if [[ -n "$pulse_path" && -S "$pulse_path" ]]; then
    cat >/etc/asound.conf <<'EOF'
pcm.!default { type pulse }
ctl.!default { type pulse }
EOF
    echo "audio: Pulse/PipeWire default device ($PULSE_SERVER)" >&2
  else
    echo "audio: ALSA default device" >&2
    if ! arecord -l >/dev/null 2>&1; then
      echo "audio: no capture device visible; pass /dev/snd or the host Pulse socket" >&2
    fi
  fi
}

if [[ "${1:-}" != "--self-check" && "${1:-}" != "--serve" && "${1:-}" != "-h" && "${1:-}" != "--help" && ! -f "${1:-}" ]]; then
  setup_audio
fi

exec /opt/tinyasr/bin/tinyasr-listen "$@"
