# OpenAI-style /v1/audio/speech for Supertonic 3. Open WebUI sends no
# language, so lingua detects it from each piece of text.
import io
import json
import os
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import soundfile
from lingua import LanguageDetectorBuilder
from supertonic import SUPPORTED_LANGUAGES, TTS, UNKNOWN_LANGUAGE

MODEL = "supertonic-3"
DEFAULT_VOICE = os.environ.get("SUPERTONIC_VOICE", "F1")
MAX_BODY = 1024 * 1024
detector = LanguageDetectorBuilder.from_all_languages().build()
lock = threading.Lock()
styles = {}
tts = None


def speech_language(text):
    language = detector.detect_language_of(text)
    code = language.iso_code_639_1.name.lower() if language else None
    return code if code in SUPPORTED_LANGUAGES else UNKNOWN_LANGUAGE


def synthesize(payload):
    text = payload.get("input")
    if not isinstance(text, str):
        raise ValueError("input must be text")
    _, unsupported = tts.model.text_processor.validate_text(text)
    text = text.translate({ord(char): " " for char in unsupported}).strip()
    if not text:
        raise ValueError("input has no speakable text")
    voice = payload.get("voice")
    if voice not in tts.voice_style_names:
        voice = DEFAULT_VOICE
    speed = min(max(float(payload.get("speed") or 1.05), 0.7), 2.0)
    lang = speech_language(text)
    with lock:
        style = styles.get(voice) or styles.setdefault(voice, tts.get_voice_style(voice))
        wav, _ = tts.synthesize(text, voice_style=style, lang=lang, speed=speed)
    buf = io.BytesIO()
    soundfile.write(buf, wav.squeeze(0), tts.sample_rate, format="WAV", subtype="PCM_16")
    print(f"speech lang={lang} voice={voice} chars={len(text)}", flush=True)
    return buf.getvalue()


class Handler(BaseHTTPRequestHandler):
    def reply(self, status, body, content_type="application/json"):
        if not isinstance(body, bytes):
            body = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def error(self, status, message):
        self.reply(status, {"error": {"message": message}})

    def do_GET(self):
        if self.path == "/health":
            self.reply(200, {"status": "ok"})
        elif self.path == "/v1/audio/models":
            self.reply(200, {"models": [{"id": MODEL}]})
        elif self.path == "/v1/audio/voices":
            self.reply(200, {"voices": [{"id": v, "name": v} for v in tts.voice_style_names]})
        else:
            self.error(404, "not found")

    def do_POST(self):
        if self.path != "/v1/audio/speech":
            return self.error(404, "not found")
        try:
            length = int(self.headers.get("Content-Length") or 0)
            if not 0 < length <= MAX_BODY:
                raise ValueError("invalid body length")
            payload = json.loads(self.rfile.read(length))
            if not isinstance(payload, dict):
                raise ValueError("body must be an object")
            audio = synthesize(payload)
        except (ValueError, TypeError) as exc:
            return self.error(400, str(exc))
        except Exception as exc:
            return self.error(500, str(exc))
        self.reply(200, audio, "audio/wav")


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-check"]:
        assert speech_language("Сегодня в Сочи пасмурно, возможен небольшой дождь.") == "ru"
        assert speech_language("It is cloudy in Sochi today with a chance of rain.") == "en"
        assert speech_language("Aujourd'hui il fait beau à Paris et le soleil brille.") == "fr"
        assert speech_language("12345") == UNKNOWN_LANGUAGE
        print("ok")
        sys.exit()
    tts = TTS(model=MODEL, auto_download=True)
    ThreadingHTTPServer(("0.0.0.0", 7788), Handler).serve_forever()
