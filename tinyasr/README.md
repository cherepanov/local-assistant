# TinyASR Docker

Local Russian speech recognition with [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR). There is no standalone `ru` pack; Russian lives in `en-ru-uk.tzf.gz`. This setup loads that pack and pins language `ru`.

```bash
./run.sh
```

Speak, then pause. Committed sentences print on the console. The first image build compiles tinyasr and downloads the Russian pack plus Silero VAD.

```bash
./run.sh recording.wav
```

## Terminal chat

Start a model with `~/dotfiles/inference/arc/start-model.sh`, then:

```bash
./run.sh --chat
```

Each finished spoken sentence goes to `http://127.0.0.1:8080/v1/chat/completions`. The reply prints in the same terminal.

## Open WebUI speech-to-text

```bash
./serve.sh
```

This keeps an OpenAI-compatible transcription API on port 8090. The parent `compose.yaml` points Open WebUI at it. Use the microphone button in the chat UI.

The image build uses host networking so dependency downloads are not stuck on Docker bridge MTU issues.
