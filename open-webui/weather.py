"""
title: Open-Meteo weather
description: Answer weather questions from Open-Meteo and skip web search for them.
requirements: lingua-language-detector
"""

import asyncio
import json
import re
import sqlite3
import urllib.parse
import urllib.request

# Terms are keyed by the ISO 639-1 code lingua returns. A language missing
# here still gets detected; weather matching then checks every list.
WEATHER_TERMS = {
    "en": re.compile(
        r"\b(weather|forecast|temperature|rain|snow|umbrella|precipitation|jacket|sunscreen)\b",
        re.I,
    ),
    "ru": re.compile(
        r"\b(погода|погоде|погоду|погодой|прогноз|температура|дождь|снег|зонт|осадки)\b",
        re.I,
    ),
    "uk": re.compile(
        r"\b(погода|погоди|погоду|прогноз|температура|дощ|сніг|парасолька|опади)\b",
        re.I,
    ),
    "de": re.compile(r"\b(wetter|vorhersage|temperatur|regen|schnee|schirm|niederschlag)\b", re.I),
    "fr": re.compile(r"\b(météo|meteo|temps|température|temperature|pluie|neige|parapluie)\b", re.I),
    "es": re.compile(r"\b(tiempo|clima|pronóstico|pronostico|temperatura|lluvia|nieve|paraguas)\b", re.I),
    "it": re.compile(r"\b(tempo|meteo|previsioni|temperatura|pioggia|neve|ombrello)\b", re.I),
    "pt": re.compile(r"\b(tempo|clima|previsão|previsao|temperatura|chuva|neve|guarda-chuva)\b", re.I),
    "pl": re.compile(r"\b(pogoda|prognoza|temperatura|deszcz|śnieg|snieg|parasol|opady)\b", re.I),
    "nl": re.compile(r"\b(weer|voorspelling|temperatuur|regen|sneeuw|paraplu|neerslag)\b", re.I),
    "tr": re.compile(r"\b(hava|tahmin|sıcaklık|sicaklik|yağmur|yagmur|kar|şemsiye|semsiye)\b", re.I),
    "ja": re.compile(r"(天気|予報|気温|雨|雪|傘)"),
    "zh": re.compile(r"(天气|天氣|预报|預報|气温|氣溫|下雨|雪)"),
    "ko": re.compile(r"(날씨|예보|기온|비|눈|우산)"),
}
LIVE_RE = re.compile(r"\bi live in\s+([^.\n]+)", re.I)
PLACE_RES = {
    "en": re.compile(r"\b(?:in|for)\s+([A-Za-z][\w\-]*(?:\s+[A-Za-z][\w\-]*){0,3})", re.I),
    "ru": re.compile(r"\b(?:в|во)\s+([^\W\d_]+(?:\s+[^\W\d_]+){0,3})", re.I),
    "uk": re.compile(r"\b(?:в|у|во)\s+([^\W\d_]+(?:\s+[^\W\d_]+){0,3})", re.I),
    "de": re.compile(r"\b(?:in|im)\s+([A-Za-zÄÖÜäöüß][\w\-]*(?:\s+[A-Za-zÄÖÜäöüß][\w\-]*){0,3})", re.I),
    "fr": re.compile(r"\b(?:à|a|en)\s+([A-Za-zÀ-ÿ][\w\-]*(?:\s+[A-Za-zÀ-ÿ][\w\-]*){0,3})", re.I),
    "es": re.compile(r"\b(?:en)\s+([A-Za-zÁÉÍÓÚÜÑáéíóúüñ][\w\-]*(?:\s+[A-Za-zÁÉÍÓÚÜÑáéíóúüñ][\w\-]*){0,3})", re.I),
}
SKIP_PLACES = {
    "today",
    "tomorrow",
    "tonight",
    "yesterday",
    "the morning",
    "this morning",
    "this evening",
    "this week",
    "the week",
    "сегодня",
    "завтра",
    "вчера",
    "сьогодні",
    "завтра",
}
WMO = {
    0: "clear",
    1: "mainly clear",
    2: "partly cloudy",
    3: "overcast",
    45: "fog",
    48: "fog",
    51: "light drizzle",
    53: "drizzle",
    55: "heavy drizzle",
    61: "slight rain",
    63: "rain",
    65: "heavy rain",
    71: "slight snow",
    73: "snow",
    75: "heavy snow",
    80: "rain showers",
    81: "rain showers",
    82: "heavy rain showers",
    95: "thunderstorm",
}
WMO_RU = {
    0: "ясно",
    1: "преимущественно ясно",
    2: "переменная облачность",
    3: "пасмурно",
    45: "туман",
    48: "туман",
    51: "слабая морось",
    53: "морось",
    55: "сильная морось",
    61: "небольшой дождь",
    63: "дождь",
    65: "сильный дождь",
    71: "небольшой снег",
    73: "снег",
    75: "сильный снег",
    80: "ливень",
    81: "ливень",
    82: "сильный ливень",
    95: "гроза",
}

_DETECTOR = None


def language_detector():
    # lingua is installed into the Open WebUI container, not the host checkout.
    global _DETECTOR
    if _DETECTOR is None:
        from lingua import LanguageDetectorBuilder

        _DETECTOR = LanguageDetectorBuilder.from_all_languages().build()
    return _DETECTOR


def detect_language(text):
    if not text or not text.strip():
        return None
    try:
        language = language_detector().detect_language_of(text)
    except Exception:
        return None
    if language is None or language.iso_code_639_1 is None:
        return None
    return language.iso_code_639_1.name.lower()


def is_weather(text, lang):
    terms = WEATHER_TERMS.get(lang or "")
    if terms is not None:
        return bool(terms.search(text or ""))
    return any(pattern.search(text or "") for pattern in WEATHER_TERMS.values())


def message_text(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "\n".join(
            part.get("text", "") for part in content if isinstance(part, dict) and part.get("type") == "text"
        )
    return ""


def place_from_text(text, lang=None):
    patterns = []
    if lang in PLACE_RES:
        patterns.append(PLACE_RES[lang])
    patterns.extend(pattern for code, pattern in PLACE_RES.items() if code != lang)
    for pattern in patterns:
        for match in pattern.finditer(text or ""):
            place = match.group(1).strip(" .,")
            if place.casefold() not in SKIP_PLACES:
                return place
    return None


def place_from_memory(user_id):
    if not user_id:
        return None
    con = sqlite3.connect("file:/app/backend/data/webui.db?mode=ro", uri=True)
    try:
        rows = con.execute(
            "SELECT content FROM memory WHERE user_id = ? AND type = 'user'",
            (user_id,),
        ).fetchall()
    finally:
        con.close()
    for (content,) in rows:
        match = LIVE_RE.search(content or "")
        if match:
            return match.group(1).strip(" .,")
    return None


def fetch_json(url):
    request = urllib.request.Request(url, headers={"User-Agent": "open-webui-weather/1.0"})
    with urllib.request.urlopen(request, timeout=8) as response:
        return json.load(response)


def geocode(place, language="en"):
    name, _, country = place.partition(",")
    languages = [language or "en"]
    if languages[0] != "en":
        languages.append("en")
    results = []
    for code in languages:
        query = urllib.parse.urlencode({"name": name.strip(), "count": 5, "language": code})
        results = fetch_json(f"https://geocoding-api.open-meteo.com/v1/search?{query}").get("results") or []
        if results:
            break
    if not results:
        return None
    country = country.strip().casefold()
    if country:
        for item in results:
            names = " ".join(
                str(item.get(key) or "") for key in ("country", "country_code")
            ).casefold()
            if country in names:
                return item
    return results[0]


def weather_label(code, lang="en"):
    labels = WMO_RU if lang == "ru" else WMO
    fallback = f"код погоды {code}" if lang == "ru" else f"weather code {code}"
    return labels.get(code, fallback)


def forecast_text(place, lang="en", geocode_language="en"):
    location = geocode(place, geocode_language)
    if not location:
        return None
    query = urllib.parse.urlencode(
        {
            "latitude": location["latitude"],
            "longitude": location["longitude"],
            "current": "temperature_2m,apparent_temperature,precipitation,weather_code,wind_speed_10m",
            "daily": "weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max",
            "timezone": "auto",
            "forecast_days": 2,
        }
    )
    data = fetch_json(f"https://api.open-meteo.com/v1/forecast?{query}")
    current = data["current"]
    daily = data["daily"]
    name = location.get("name") or place
    country = location.get("country")
    title = f"{name}, {country}" if country else name
    russian = lang == "ru"
    lines = [
        f"Погода для {title} по данным Open-Meteo:" if russian else f"Weather for {title} from Open-Meteo:",
        (
            f"Сейчас: {current['temperature_2m']}°C, ощущается как {current['apparent_temperature']}°C, "
            f"{weather_label(current['weather_code'], lang)}, ветер {current['wind_speed_10m']} км/ч, "
            f"осадки {current['precipitation']} мм."
            if russian
            else (
                f"Now: {current['temperature_2m']}°C, feels {current['apparent_temperature']}°C, "
                f"{weather_label(current['weather_code'])}, wind {current['wind_speed_10m']} km/h, "
                f"precipitation {current['precipitation']} mm."
            )
        ),
    ]
    day_labels = ("Сегодня", "Завтра") if russian else ("Today", "Tomorrow")
    for index, label in enumerate(day_labels):
        rain = daily["precipitation_probability_max"][index]
        if russian:
            lines.append(
                f"{label}: {daily['temperature_2m_min'][index]}–{daily['temperature_2m_max'][index]}°C, "
                f"{weather_label(daily['weather_code'][index], lang)}, вероятность осадков {rain}%."
            )
        else:
            lines.append(
                f"{label}: {daily['temperature_2m_min'][index]}–{daily['temperature_2m_max'][index]}°C, "
                f"{weather_label(daily['weather_code'][index])}, precipitation chance {rain}%."
            )
    if russian:
        lines.append("Ответь по этому прогнозу.")
    elif lang and lang != "en":
        lines.append(f"Answer from this forecast in the user's language ({lang}).")
    else:
        lines.append("Answer from this forecast.")
    return "\n".join(lines)


class Filter:
    async def inlet(self, body: dict, __user__: dict | None = None) -> dict:
        messages = body.get("messages") or []
        if not messages or messages[-1].get("role") != "user":
            return body
        text = message_text(messages[-1].get("content"))
        lang = detect_language(text)
        if not is_weather(text, lang):
            return body
        place = place_from_text(text, lang)
        geocode_language = lang or "en"
        if not place:
            place = place_from_memory((__user__ or {}).get("id"))
            geocode_language = "en"
        if not place:
            return body
        try:
            forecast = await asyncio.to_thread(forecast_text, place, lang or "en", geocode_language)
        except Exception:
            return body
        if not forecast:
            return body
        content = messages[-1].get("content")
        if isinstance(content, list):
            messages[-1]["content"] = [*content, {"type": "text", "text": forecast}]
        else:
            messages[-1]["content"] = f"{text}\n\n{forecast}"
        features = dict(body.get("features") or {})
        features["web_search"] = False
        body["features"] = features
        return body


if __name__ == "__main__":
    assert place_from_text("weather today") is None
    assert place_from_text("What's the forecast for tomorrow?") is None
    assert place_from_text("weather in Moscow") == "Moscow"
    assert place_from_text("weather in sochi") == "sochi"
    assert place_from_text("погода в Сочи", "ru") == "Сочи"
    assert place_from_text("Какая погода сегодня?", "ru") is None
    assert is_weather("Какая погода сегодня?", "ru")
    assert is_weather("weather today", "en")
    assert is_weather("Quel temps fait-il aujourd'hui à Paris?", "fr")
    assert not is_weather("hello there", "en")
    assert LIVE_RE.search("I live in Sochi, Russia").group(1) == "Sochi, Russia"
    assert weather_label(3) == "overcast"
    assert weather_label(3, "ru") == "пасмурно"
    print("ok")
