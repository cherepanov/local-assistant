# local-assistant

Local Open WebUI assistant: llama.cpp on an Intel Arc GPU, TinyASR speech-to-text, and Supertonic 3 text-to-speech.

| Path | Role |
|------|------|
| `setup.sh` | silently checks out the Arc launcher, starts the model, and brings up Compose |
| `compose.yaml` | Open WebUI, TinyASR, Supertonic, and Caddy |
| `caddy/` | Caddyfile that serves Open WebUI over local HTTPS |
| `open-webui/` | Open WebUI image, saved config, guest seed, and Open-Meteo weather filter |
| `tinyasr/` | TinyASR speech-to-text server |
| `supertonic/` | Supertonic 3 text-to-speech server |
| `start-open-webui.sh` | standalone Open WebUI for a llama-server already running on the host |

## Start

```bash
./setup.sh [modelname-or-hf-link]
```

`setup.sh` checks out `inference/arc` from `cherepanov/dotfiles` (override with `ARC_REPO` and `ARC_REF`), starts the selected model with `start-model.sh --non-interactive`, and runs `docker compose up -d --build`. The last selected model is reused on the next run. Output goes to `.state/setup.log` and `.state/model.log`.

`MODEL_START` replaces that launcher with another executable `start-model.sh`. `LLAMA_API_KEY_FILE` is the API key sent to llama-server. On the N100 host, after `inference/n100/setup.sh`:

```bash
MODEL_START=$HOME/dotfiles/inference/n100/start-model.sh \
LLAMA_API_KEY_FILE=$HOME/llm/api-key \
./setup.sh qwen4
```

Open WebUI is at https://localhost and, on the LAN, at `https://<lan-ip>`. Caddy uses its internal CA, so the browser warns until that CA is trusted. The CA certificate is in the `caddy-data` volume at `/data/caddy/pki/authorities/local/root.crt`. Port 3000 stays on HTTP. If `ufw` is enabled, allow TCP 443 from the LAN.

Its settings come from `open-webui/config.py`. The guest account is seeded once from `open-webui/guest.toml` after the first admin signup. Until that admin exists, the container logs a warning and keeps waiting. Later edits to the TOML are ignored while that guest remains. Other users, chats, and memories stay in the `open-webui` Docker volume.

The model runs on the host through the llama.cpp build in `~/llm-intel`. Stop it with `kill "$(cat .state/model.pid)"`.

## Behavior

- Open WebUI uses the llama.cpp provider. It sends `LLAMA_API_KEY_FILE` when that is set, and otherwise uses no auth. Tool Search and DuckDuckGo web search are on, and function calling defaults to Legacy so Open WebUI runs web search itself. `BYPASS_MODEL_ACCESS_CONTROL` is on, so signed-in users can see and use the connection models.
- Weather questions use Open-Meteo. lingua detects the message language, and the city comes from the message or from a saved memory such as `I live in Sochi, Russia`.
- The seeded guest logs in with the email and password in `open-webui/guest.toml`. That file also holds the guest profile, interface defaults, and memories.
- Supertonic detects each reply's language with lingua and speaks it in that language. Unsupported languages use its fallback mode.

## Standalone Open WebUI

```bash
~/dotfiles/inference/arc/start-model.sh qwen2.5-coder-7b-instruct-q4_k_m
./start-open-webui.sh [--port PORT] [--model-port PORT]
```

This starts Open WebUI and TinyASR against the host llama-server. It uses the same ports as Compose, so run `docker compose down` first.
