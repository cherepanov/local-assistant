FROM python:3.12-slim

ENV SUPERTONIC_CACHE_DIR=/models/supertonic3 \
    SUPERTONIC_INTRA_OP_THREADS=4 \
    HF_HOME=/tmp/hf \
    PYTHONUNBUFFERED=1

RUN pip install --no-cache-dir --root-user-action=ignore \
        supertonic==1.3.1 lingua-language-detector==2.2.0 \
    && python -c "from supertonic import TTS; TTS(auto_download=True)" \
    && rm -rf /tmp/hf

COPY server.py /app/server.py
RUN python /app/server.py --self-check

EXPOSE 7788
CMD ["python", "/app/server.py"]
