# syntax=docker/dockerfile:1
# vam/python:1: the standard base (vam/base:2) plus Debian's scientific Python set: scipy,
# scikit-learn and matplotlib on top of the base's pandas and numpy. Build time only.
# Libraries Debian does not package (pyarrow, polars) come with a skill's hashed lockfile.
#
# scripts/build-rootfs.sh --image python builds the base first and passes it as BASE_IMAGE.
ARG BASE_IMAGE
FROM ${BASE_IMAGE}

ARG SNAPSHOT_TIMESTAMP

ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8 MPLBACKEND=Agg

# The base recipe removes its apt config at the end, so the same snapshot is written again.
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
    apt-get install -y --no-install-recommends \
      python3-scipy python3-sklearn python3-matplotlib

# Bytecode is compiled now because the guest root is read-only. The pip block of the base
# stays: nothing installs in the guest.
RUN set -eux; \
    python3 -m compileall -q /usr/lib/python3 /usr/lib/python3.*/ ; \
    ls /usr/lib/python3*/EXTERNALLY-MANAGED; \
    if pip install --no-input --disable-pip-version-check six >/dev/null 2>&1; then echo "pip install must fail" >&2; exit 1; fi; \
    python3 -c "import scipy, sklearn, matplotlib, pandas, numpy, requests, pydantic, dateutil, openpyxl"; \
    python3 -c "import matplotlib; assert matplotlib.get_backend().lower() == 'agg'"

RUN set -eux; \
    apt-get clean; \
    rm -rf /var/lib/apt/lists/* /var/cache/apt/* /var/cache/debconf/*-old /var/lib/dpkg/*-old \
      /var/log/* /tmp/* /var/tmp/* /root/.cache /etc/apt/apt.conf.d/90vam /etc/dpkg/dpkg.cfg.d/90vam-slim
