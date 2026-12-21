# appa-kagent-adk: the OpenAPPA python runtime image for kagent.
#
# One layer over kagent's published runtime image: the appa-kagent-adk
# package and its entrypoint. The base stays as published — same venv,
# same user, same ports. `APPA_ENABLED` selects what the entrypoint
# serves. The image leaves it unset, so it serves the stock kagent
# startup. `APPA_ENABLED=true` replays that startup with the OpenAPPA
# construction deltas, and needs `APPA_RUNTIME_URL`.
#
#   docker build -t appa-kagent-adk integrations/kagent/appa-kagent-adk
#   (build context: this directory)
#
# The controller appends `--host <bind> --port 8080 --filepath /config`
# to the entrypoint, exactly as it does for the stock image.
#
# The package is a pure-python wheel built in a first stage: kagent's
# base image runs uv offline, so the final install takes a prebuilt
# wheel with --no-deps (the base venv already carries google-adk and
# httpx at the versions kagent locked) and needs no build backend and
# no network.
#
# Each FROM and COPY --from pins its base image by digest. The tag beside the digest names the version.

ARG KAGENT_APP_IMAGE=cr.kagent.dev/kagent-dev/kagent/app:0.9.12@sha256:5ee30b4584e8de3266eb3cc11f5c46e8627716339d04d14166c50bda5f0f4182

FROM python:3.13-slim@sha256:e48f59cdba69a3cbd9ed2cf0f348d90d45a8d350d98134cf1070bc106ee9ed90 AS wheel
COPY --from=ghcr.io/astral-sh/uv:0.11.15@sha256:e590846f4776907b254ac0f44b5b380347af5d90d668138ca7938d1b0c2f98d3 /uv /usr/local/bin/uv
COPY . /pkg
RUN uv build --wheel /pkg --out-dir /dist

# CPython 3.13.18 for the base's uv-managed interpreter: kagent 0.9.12 ships
# 3.13.13, which lacks the ssl fix for CVE-2026-115557. The same
# python-build-standalone install_only build uv installs, digests from the
# 20261110 release's SHA256SUMS.
FROM python:3.13-slim@sha256:e48f59cdba69a3cbd9ed2cf0f348d90d45a8d350d98134cf1070bc106ee9ed90 AS cpython
ARG TARGETARCH
RUN case "${TARGETARCH}" in \
      amd64) arch=x86_64 digest=50c774f6674740739f791c05a9177ed03e2fe02abebda9bca3512eb7309b37cc ;; \
      arm64) arch=aarch64 digest=d25a65036d5e149db902fa52ad65878d0c00e9301360ec197832f99063087e9e ;; \
      *) exit 1 ;; \
    esac \
 && python3 -c 'import hashlib, sys, urllib.request; data = urllib.request.urlopen(sys.argv[1]).read(); assert hashlib.sha256(data).hexdigest() == sys.argv[2]; open("/tmp/cpython.tar.gz", "wb").write(data)' \
      "https://github.com/astral-sh/python-build-standalone/releases/download/20261110/cpython-3.13.18+20261110-${arch}-unknown-linux-gnu-install_only.tar.gz" "${digest}" \
 && mkdir -p "/out/cpython-3.13.18-linux-${arch}-gnu" \
 && tar -xzf /tmp/cpython.tar.gz -C "/out/cpython-3.13.18-linux-${arch}-gnu" --strip-components=1

FROM ${KAGENT_APP_IMAGE}
ARG TARGETARCH
# Fixes the base ships without: Wolfi curl and brotli past CVE-2026-19931 and
# CVE-2026-111497, and CPython 3.13.18. The new curl links OpenSSL 4.0, whose
# library package clashes with the openssl CLI package (both own
# /etc/ssl/openssl.cnf). Nothing depends on that CLI, kagent 0.10's base no
# longer ships it, and it is the only importer of the OpenSSL CMP client
# (CVE-2026-63073), so it goes. Both venvs reach Python through the
# /python/cpython-3.13-linux-<arch>-gnu link uv made, so repointing it moves
# them to the new interpreter; their packages are unchanged.
# The base's world file pins busybox, ca-certificates-bundle, libcrypto3,
# libssl3 and zlib to exact versions, which apk upgrade keeps, so apk add
# raises those pins. ca-certificates, npm-12, git and the iconv data git
# needs are held to releases past the 7-day release cooldown. uv and uvx
# move to 0.11.26 on the same line. The base's sandbox runtime pins
# brace-expansion 5.0.6; it moves to 5.0.11 on the same major line, with the
# same balanced-match dependency, checked against the registry's digest.
USER root
COPY --from=cpython --chown=python:pythongroup /out/ /python/
COPY --from=ghcr.io/astral-sh/uv:0.11.26@sha256:3d868e555f8f1dbc324afa005066cd11e1053fc4743b9808ca8025283e65efa5 /uv /uvx /usr/local/bin/
RUN apk del --no-cache openssl \
 && apk upgrade --no-cache curl libcurl-openssl4 libbrotlicommon1 libbrotlidec1 libbrotlienc1 \
      libexpat1 node-gyp \
 && apk add --no-cache 'ca-certificates~20261020' 'ca-certificates-bundle~20261020' \
      'zlib>=1.3.2.1_rc20260601-r0' 'busybox>=1.38.0-r1' 'libcrypto3>=3.6.3-r5' \
      'libssl3>=3.6.3-r5' 'npm-12=12.2.3-r5' 'git=2.56.1-r4' \
      'glibc-2.43-iconv-common=2.43-r39' \
 && curl -fsSL -o /tmp/brace-expansion.tgz \
      https://registry.npmjs.org/brace-expansion/-/brace-expansion-5.0.11.tgz \
 && echo '6b08a08e18ba70b4e1f746ddc3af9027d0ad9899b26211088bbd2209b73c468ce7d38170f457902018effc4db61451ae086c756cb27251f07ae31feccd449752  /tmp/brace-expansion.tgz' | sha512sum -c - \
 && cd /opt/sandbox-runtime/node_modules/brace-expansion \
 && rm -rf dist LICENSE README.md package.json \
 && tar -xzf /tmp/brace-expansion.tgz --strip-components=1 --no-same-owner \
 && rm /tmp/brace-expansion.tgz \
 && node -e 'const fs = require("fs"), f = "/opt/sandbox-runtime/package-lock.json", l = JSON.parse(fs.readFileSync(f)), e = l.packages["node_modules/brace-expansion"]; Object.assign(e, { version: "5.0.11", resolved: "https://registry.npmjs.org/brace-expansion/-/brace-expansion-5.0.11.tgz", integrity: "sha512-awigjhi6cLTh90bdw6+QJ9CtmJmyYhEIi70iCbc8Rozn04Fw9FeQIBjv/E22FFGuCGx1bLJyUfB64x/szUSXUg==" }); fs.writeFileSync(f, JSON.stringify(l, null, 2) + "\n")' \
 && node -e 'const expand = require("/opt/sandbox-runtime/node_modules/brace-expansion"); const r = (expand.expand || expand)("a{b,c}"); if (r.join() !== "ab,ac") process.exit(1)' \
 && cd / \
 && case "${TARGETARCH}" in amd64) arch=x86_64 ;; arm64) arch=aarch64 ;; *) exit 1 ;; esac \
 && ln -sfn "/python/cpython-3.13.18-linux-${arch}-gnu" "/python/cpython-3.13-linux-${arch}-gnu" \
 && rm -rf "/python/cpython-3.13.13-linux-${arch}-gnu" \
 && sed -i 's/^version_info = .*/version_info = 3.13.18/' /.kagent/.venv/pyvenv.cfg /.kagent/sandbox-venv/pyvenv.cfg \
 && /.kagent/.venv/bin/python -c 'import sys, ssl, kagent.adk; assert sys.version_info[:3] == (3, 13, 18), sys.version' \
 && /.kagent/sandbox-venv/bin/python -c 'import sys; assert sys.version_info[:3] == (3, 13, 18), sys.version'
USER python
# Newer releases of packages kagent locked in its venv. The base sets
# UV_OFFLINE, so this one install goes online; the check keeps every
# package's requirements satisfied. --no-cache keeps the downloaded wheels out
# of the image: the base's uv cache sits in /.kagent/cache.
RUN UV_OFFLINE=0 uv pip install --no-cache --python /.kagent/.venv/bin/python \
      aiohttp==3.14.4 anyio==4.14.2 certifi==2026.10.18 cryptography==50.0.0 \
      filelock==4.2.1 httplib2==0.32.0 joserfc==1.7.5 mcp==1.30.0 pyarrow==23.0.1 \
      pyasn1==0.6.5 pyjwt==2.14.0 pyopenssl==26.4.0 sqlparse==0.6.0 urllib3==2.8.0 \
      yarl==1.25.1 \
 && uv pip check --python /.kagent/.venv/bin/python
COPY --from=wheel --chown=python:pythongroup /dist/ /tmp/appa-dist/
RUN uv pip install --python /.kagent/.venv/bin/python --no-deps --offline /tmp/appa-dist/*.whl

ENTRYPOINT ["appa-kagent-adk"]
