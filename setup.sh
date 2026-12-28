#!/usr/bin/env bash
# Silently check out the Arc launcher, start the selected model, and bring up the stack.
# Usage: ./setup.sh [modelname-or-hf-link]
set -Eeuo pipefail

cd "$(dirname "$0")"
ARC_REPO="${ARC_REPO:-https://github.com/cherepanov/dotfiles.git}"
ARC_REF="${ARC_REF:-master}"
STATE="$PWD/.state"
ARC="$STATE/dotfiles/inference/arc"
LOG="$STATE/setup.log"
MODEL_LOG="$STATE/model.log"
mkdir -p "$STATE"

MODEL="${1:-$(cat "$STATE/model" 2>/dev/null || echo qwen2.5-coder-7b-instruct-q4_k_m)}"

exec 3>&2 >"$LOG" 2>&1 </dev/null
trap 'echo "setup failed; see $LOG" >&3; tail -n 20 "$LOG" >&3' ERR
export GIT_TERMINAL_PROMPT=0

# --- Arc launcher ---
if [[ -d "$STATE/dotfiles/.git" ]]; then
    git -C "$STATE/dotfiles" remote set-url origin "$ARC_REPO"
    git -C "$STATE/dotfiles" fetch -q --depth 1 origin "$ARC_REF"
    git -C "$STATE/dotfiles" checkout -q --detach FETCH_HEAD
else
    git clone -q --depth 1 --filter=blob:none --sparse --branch "$ARC_REF" "$ARC_REPO" "$STATE/dotfiles"
    git -C "$STATE/dotfiles" sparse-checkout set inference/arc
fi
grep -q -- --non-interactive "$ARC/start-model.sh" || {
    echo "$ARC_REPO@$ARC_REF has no start-model.sh --non-interactive"
    false
}

# --- Model ---
served_model() {
    curl -fsS -m 2 http://127.0.0.1:8080/v1/models 2>/dev/null \
        | python3 -c 'import json,sys; print(json.load(sys.stdin)["data"][0]["id"])' 2>/dev/null || true
}

# Drop a leftover Compose llama service before the host launcher takes port 8080.
docker compose up -d --no-start --remove-orphans

previous="$(cat "$STATE/model" 2>/dev/null || true)"
if [[ -n "$(served_model)" && -n "$previous" && "$MODEL" != "$previous" && -f "$STATE/model.pid" ]]; then
    kill "$(cat "$STATE/model.pid")" 2>/dev/null || true
    for _ in $(seq 1 30); do [[ -z "$(served_model)" ]] && break; sleep 1; done
fi

if [[ -z "$(served_model)" ]]; then
    setsid "$ARC/start-model.sh" --non-interactive "$MODEL" >"$MODEL_LOG" 2>&1 3>&- &
    pid=$!
    echo "$pid" >"$STATE/model.pid"
    until curl -fsS -m 2 -o /dev/null http://127.0.0.1:8080/health 2>/dev/null; do
        if ! kill -0 "$pid" 2>/dev/null; then
            cat "$MODEL_LOG"
            false
        fi
        sleep 2
    done
elif [[ "$MODEL" != "$previous" ]]; then
    # Succeeds only when the running server already serves this model.
    "$ARC/start-model.sh" --non-interactive "$MODEL"
fi
echo "$MODEL" >"$STATE/model"

# --- Open WebUI, speech-to-text, text-to-speech ---
docker compose up -d --build --remove-orphans --wait --wait-timeout 300
