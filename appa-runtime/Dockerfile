# appa-runtime: the shared policy process for a cluster.
#
# The image carries the `appa` binary and the batteries of this release
# at `/opt/appa/batteries`. A deployment mounts policy at
# `APPA_CONFIG` and the trajectory log at `APPA_DB`. The shared runtime
# listens on every interface so Docker and Kubernetes can reach it directly.
#
#   docker build -f appa-runtime/Dockerfile -t appa-runtime .
#   docker run -e APPA_MCP_ALLOWED_HOST=localhost:18787,127.0.0.1:18787 -p 18787:18787 appa-runtime
#   (build context: the repository root)
#
# `appa yell` from inside the image sends to APPA_YELL_ENDPOINT, given as a
# build argument and exported to the running process. The binary itself is a
# development build with nothing compiled in — a release-style build would
# also need the release plugin digest and would switch how the binary resolves
# its plugin, neither of which a container wants — so the address rides as the
# runtime override the binary honours. Left empty, the image cannot send.
#
# Each FROM pins its base image by digest. The tag beside the digest names the version.

FROM rust:1.100-bookworm@sha256:ade39a710ef85f3506cffcfec3e8a24ba090badef1dff2fb798f71d878833fea AS builder
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY appa-example-agent appa-example-agent
COPY appa-agent-python appa-agent-python
COPY appa-engine appa-engine
COPY appa-file-tracker appa-file-tracker
COPY appa-package appa-package
COPY appa-policy appa-policy
COPY appa-runtime appa-runtime
COPY appa-runtime-api appa-runtime-api
COPY appa-temporal appa-temporal
COPY appa-adapter-amp appa-adapter-amp
COPY appa-adapter-opencode appa-adapter-opencode
COPY appa-adapter-claude-code appa-adapter-claude-code
COPY appa-adapter-kagent appa-adapter-kagent
COPY appa-builtin appa-builtin
COPY appa-eventlog appa-eventlog
COPY bench bench
COPY website-chat-playground website-chat-playground
# appa's build.rs stages these two plugin trees into the binary's build
# identity. Kagent harness and chart changes must not invalidate this compile.
COPY marketplace/plugins/claude-code marketplace/plugins/claude-code
COPY marketplace/batteries marketplace/batteries
COPY integrations/appa-guide integrations/appa-guide
COPY website/content/docs/contracts.md website/content/docs/contracts.md
# appa ui embeds the brand lockups: the light one as the favicon, the dark one in the header.
COPY website/public/brand/openappa-lockup-light.svg website/public/brand/openappa-lockup-light.svg
COPY website/public/brand/openappa-lockup-dark.svg website/public/brand/openappa-lockup-dark.svg
# The salt `appa yell` signs reports with. Compiled in by client.rs, so the
# build needs the file even though nothing in the image reads it.
COPY receiver/appa-yell/salt.txt receiver/appa-yell/salt.txt
RUN cargo build --release --locked --package appa

FROM dhi.io/python:3.13.18-debian13-dev@sha256:02e72cc2c83c22c06fcb4cbe23c54edb339e248bee4774ac640fabac635529a6
# curl stays on the 8.14.1-2+deb13u7+dhi1 build and OpenSSL moves to Debian's
# 3.5.10-1~deb13u1 build: the newer DHI builds of both are inside the 7-day
# release cooldown. Drop these pins once they are past it.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
         curl=8.14.1-2+deb13u7+dhi1 libcurl4t64=8.14.1-2+deb13u7+dhi1 \
         libssl3t64=3.5.10-1~deb13u1 openssl=3.5.10-1~deb13u1 \
         openssl-provider-legacy=3.5.10-1~deb13u1 \
    && rm -rf /var/lib/apt/lists/* \
    && python -m venv /opt/appa-venv \
    && /opt/appa-venv/bin/pip install --no-cache-dir 'pyyaml==6.0.2' \
    && mkdir -p /opt/appa /etc/appa \
    && mkdir -p /var/lib/appa \
    && chown 65532:65532 /var/lib/appa /etc/appa

ENV PATH=/opt/appa-venv/bin:$PATH

COPY --from=builder --chown=65532:65532 /build/target/release/appa /usr/local/bin/appa
COPY --chown=65532:65532 marketplace/batteries /opt/appa/batteries
COPY --chown=65532:65532 scripts/appa-refresh-batteries.py /usr/local/bin/appa-refresh-batteries
COPY --chown=65532:65532 scripts/appa-guide-runtime.py /opt/appa/appa-guide-runtime
RUN chmod 0755 /usr/local/bin/appa-refresh-batteries /opt/appa/appa-guide-runtime \
    && for operation in apply-annotator runtime-state include-battery update-policy reload-policy refresh-batteries; do \
         ln -s /opt/appa/appa-guide-runtime "/usr/local/bin/appa-guide-${operation}"; \
       done

USER 65532:65532
ARG APPA_YELL_ENDPOINT=
ENV APPA_YELL_ENDPOINT=${APPA_YELL_ENDPOINT}
ENV APPA_CONFIG=/etc/appa/appa.toml
ENV APPA_DB=/var/lib/appa/appa.db
ENV APPA_BATTERIES_DIR=/opt/appa/batteries
ENV APPA_GUIDE_RUNTIME_URL=http://127.0.0.1:18787
ENV APPA_PERSISTENCE_ENABLED=false
WORKDIR /var/lib/appa
EXPOSE 18787
ENTRYPOINT ["/usr/local/bin/appa"]
CMD ["runtime", "--adapter", "kagent", "--listen", "0.0.0.0:18787"]
