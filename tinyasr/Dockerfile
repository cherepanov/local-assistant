# syntax=docker/dockerfile:1.7

FROM rust:1.93-bookworm AS build

ARG TINYASR_REF=39021c5372df3d311c9968583c60331e03ab097b
ARG HF_REV=7a22af6ecb5b28aab96afb92be6b528b079a4d7d

ENV DEBIAN_FRONTEND=noninteractive
ENV RUSTFLAGS="-C target-cpu=native"

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        git \
        gzip \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src

RUN git init -q tinyasr \
    && git -C tinyasr remote add origin https://github.com/dkaraush/tinyasr.git \
    && git -C tinyasr config remote.origin.promisor true \
    && git -C tinyasr config remote.origin.partialclonefilter blob:none \
    && git -C tinyasr sparse-checkout set src include Cargo.toml LICENSE \
    && for i in 1 2 3 4 5; do \
         git -C tinyasr fetch -q --filter=blob:none --depth 1 origin "${TINYASR_REF}" && break; \
         echo "tinyasr fetch failed, retry $i" >&2; \
         sleep $((i * 2)); \
         test "$i" -lt 5; \
       done \
    && git -C tinyasr checkout -q FETCH_HEAD \
    && test -f tinyasr/Cargo.toml \
    && test -f tinyasr/src/lib.rs

COPY Cargo.toml /src/Cargo.toml
COPY src /src/src

RUN cargo build --release

RUN mkdir -p /opt/tinyasr/model \
    && curl -fsSL "https://huggingface.co/TelegramMessenger/TinyASR/resolve/${HF_REV}/models/en-ru-uk.tzf.gz" \
        | gzip -dc > /opt/tinyasr/model/en-ru-uk.tzf \
    && curl -fsSL "https://huggingface.co/TelegramMessenger/TinyASR/resolve/${HF_REV}/models/silero_vad.onnx.gz" \
        | gzip -dc > /opt/tinyasr/model/silero_vad.onnx \
    && test -s /opt/tinyasr/model/en-ru-uk.tzf \
    && test -s /opt/tinyasr/model/silero_vad.onnx \
    && ./target/release/tinyasr-listen --self-check

FROM debian:bookworm-slim

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update && apt-get install -y --no-install-recommends \
        alsa-utils \
        ca-certificates \
        ffmpeg \
        libasound2-plugins \
        libpulse0 \
        pulseaudio-utils \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /opt/tinyasr/model /opt/tinyasr/bin

COPY --from=build /src/target/release/tinyasr-listen /opt/tinyasr/bin/
COPY --from=build /opt/tinyasr/model /opt/tinyasr/model
COPY entrypoint.sh /opt/tinyasr/entrypoint.sh

RUN chmod +x /opt/tinyasr/entrypoint.sh /opt/tinyasr/bin/tinyasr-listen \
    && /opt/tinyasr/bin/tinyasr-listen --self-check

WORKDIR /opt/tinyasr
ENTRYPOINT ["/opt/tinyasr/entrypoint.sh"]
