FROM ghcr.io/home-assistant/base:latest@sha256:79952bf1e1155b2b2480898792a3168a133bc4c094ed5c0bf343fc2a0d06f858

# Install curl for downloading the binary
RUN apk add --no-cache curl

# Copy run script
COPY run.sh /
RUN chmod a+x /run.sh

# Labels
LABEL \
    io.hass.name="segelflug-classifieds" \
    io.hass.description="Segelflug.de Kleinanzeigen Telegram Bot" \
    io.hass.arch="aarch64|amd64" \
    io.hass.type="addon" \
    io.hass.version="1.1.0"

CMD [ "/run.sh" ]
