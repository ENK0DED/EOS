# Build only from the self-contained context produced by prepare.sh.
FROM rust:1.99.1-trixie AS builder
WORKDIR /build/rust
COPY rust/ ./
COPY src/akkudoktoreos/data/ /build/src/akkudoktoreos/data/
ENV CARGO_BUILD_JOBS=2
RUN cargo build --locked --offline --release -p eos-server --bin wattwerk

# Supervisor can supply a musl base. The native executable needs glibc.
FROM debian:trixie-slim
ARG BUILD_VERSION=dev
ARG TARGETARCH
ARG BUILD_ARCH=${TARGETARCH}
# Supervisor binds a fresh, root-owned /data over the image directory.
ARG START_USER=0:0
LABEL io.hass.type="addon" \
      io.hass.version="${BUILD_VERSION}" \
      io.hass.arch="${BUILD_ARCH}" \
      org.opencontainers.image.source="https://github.com/ENK0DED/EOS" \
      org.opencontainers.image.licenses="Apache-2.0"

WORKDIR /opt/wattwerk
COPY --from=builder /build/rust/target/release/wattwerk /usr/local/bin/wattwerk
COPY run.sh /usr/local/bin/wattwerk-run
COPY web/ web/
COPY solar/ solar/
COPY src/akkudoktoreos/data/profile/ package/data/profile/
COPY licenses/ licenses/
COPY DOCS.md ./
ENV HOME=/data \
    EOS_DIR=/data \
    EOS_DATA_DIR=/data \
    EOS_CONFIG_DIR=/data/config \
    EOS_HEALTHCHECK_PORT_FILE=/data/health-port \
    WATTWERK_WEB_ROOT=/opt/wattwerk/web \
    WATTWERK_PACKAGE_ROOT=/opt/wattwerk/package \
    EOS_SOLAR_DATA=/opt/wattwerk/solar

RUN command -v setpriv && chmod 755 /usr/local/bin/wattwerk-run \
    && chmod -R a+rX /opt/wattwerk \
    && install -d -m 0700 -o 10001 -g 10001 /data /data/config
VOLUME ["/data"]
EXPOSE 8503
USER 10001:10001
RUN wattwerk --help > /dev/null
USER ${START_USER}
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
    CMD ["/usr/local/bin/wattwerk-run", "--healthcheck"]
ENTRYPOINT ["/usr/local/bin/wattwerk-run"]
CMD ["--host", "0.0.0.0", "--port", "8503"]
