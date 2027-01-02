FROM ghcr.io/open-webui/open-webui:main
RUN pip install --no-cache-dir --root-user-action=ignore lingua-language-detector==2.2.0
COPY config.py weather.py entrypoint.sh seed_guest.py guest.toml /opt/arc/
