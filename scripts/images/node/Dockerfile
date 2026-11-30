# syntax=docker/dockerfile:1
# vam/node:1: the standard base (vam/base:2) plus Node.js 24 LTS and npm from the official
# tarball, version and sha256 pinned in scripts/base/pins. Build time only.
#
# scripts/build-rootfs.sh --image node builds the base first and passes it as BASE_IMAGE.
ARG BASE_IMAGE
FROM ${BASE_IMAGE}

ARG SNAPSHOT_TIMESTAMP
ARG NODE_VERSION
ARG NODE_SHA256

ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8

# Node needs libstdc++ and libgcc, which the base does not carry. The base recipe removes its
# apt config at the end, so the same snapshot is written again.
RUN set -eux; \
    printf 'Acquire::Check-Valid-Until "false";\nAcquire::Retries "5";\n' > /etc/apt/apt.conf.d/90vam; \
    printf '%s\n' \
      "deb http://snapshot.debian.org/archive/debian/${SNAPSHOT_TIMESTAMP}/ trixie main" \
      "deb http://snapshot.debian.org/archive/debian/${SNAPSHOT_TIMESTAMP}/ trixie-updates main" \
      "deb http://snapshot.debian.org/archive/debian-security/${SNAPSHOT_TIMESTAMP}/ trixie-security main" \
      > /etc/apt/sources.list; \
    printf 'path-exclude=/usr/share/man/*\npath-exclude=/usr/share/info/*\npath-exclude=/usr/share/locale/*\npath-exclude=/usr/share/doc/*\npath-include=/usr/share/doc/*/copyright\n' \
      > /etc/dpkg/dpkg.cfg.d/90vam-slim; \
    apt-get update; \
    apt-get install -y --no-install-recommends libstdc++6 libgcc-s1

# Node.js (glibc, linux-x64), version and sha256 pinned; installed under /usr/local so that
# `node` is /usr/local/bin/node, where the guest looks for it.
RUN set -eux; \
    case "${NODE_VERSION}${NODE_SHA256}" in *UNRESOLVED*) echo "scripts/base/pins has an unresolved Node pin; run scripts/base/resolve-pins.sh --write" >&2; exit 1;; esac; \
    curl -fsSL -o /tmp/node.tgz \
      "https://nodejs.org/dist/${NODE_VERSION}/node-${NODE_VERSION}-linux-x64.tar.gz"; \
    echo "${NODE_SHA256}  /tmp/node.tgz" | sha256sum -c -; \
    tar -xzf /tmp/node.tgz -C /usr/local --strip-components=1 --no-same-owner \
      --exclude='*/CHANGELOG.md' --exclude='*/README.md' --exclude='*/share/doc' \
      --exclude='*/share/man' --exclude='*/include'; \
    rm -f /tmp/node.tgz; \
    /usr/local/bin/node --version; \
    /usr/local/bin/npm --version

# Nothing installs in the guest (locked decision 5): npm has no registry to reach, as pip has no
# index, and a skill brings its packages by lockfile.
RUN set -eux; \
    mkdir -p /usr/local/etc; printf 'offline=true\nfund=false\naudit=false\nupdate-notifier=false\n' > /usr/local/etc/npmrc; \
    if HOME=/tmp npm install --no-save --prefix /tmp/npmprobe left-pad >/dev/null 2>&1; then echo "npm install must fail" >&2; exit 1; fi; \
    node -e 'console.log(process.versions.node)'; \
    rm -rf /tmp/npmprobe /root/.npm

RUN set -eux; \
    apt-get clean; \
    rm -rf /var/lib/apt/lists/* /var/cache/apt/* /var/cache/debconf/*-old /var/lib/dpkg/*-old \
      /var/log/* /tmp/* /var/tmp/* /root/.cache /etc/apt/apt.conf.d/90vam /etc/dpkg/dpkg.cfg.d/90vam-slim
