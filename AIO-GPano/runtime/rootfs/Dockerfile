# Build with: docker buildx build --platform linux/arm64 --load -t aio-gpano-rootfs .
# This is a userspace image only; it is not a bootable VM or privileged container.
FROM --platform=linux/arm64 debian:trixie-slim
ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    LC_ALL=C.UTF-8 \
    HOME=/root

RUN apt-get update && apt-get install -y --no-install-recommends \
      bash \
      ca-certificates \
      coreutils \
      findutils \
      gawk \
      grep \
      sed \
      tar \
      gzip \
      hugin-tools \
      enblend \
      libimage-exiftool-perl \
    && rm -rf /var/lib/apt/lists/* /var/cache/apt/archives/*

RUN mkdir -p /opt/aio-gpano /work /output /root \
    && dpkg-query -W -f='${binary:Package}\t${Version}\n' | sort > /opt/aio-gpano/packages.manifest
COPY template.pto /opt/aio-gpano/template.pto
COPY smoke-test.sh /opt/aio-gpano/smoke-test.sh
RUN chmod 0755 /opt/aio-gpano/smoke-test.sh \
    && printf 'AIO GPano rootfs\\n' > /etc/aio-gpano-rootfs
WORKDIR /work
CMD ["/bin/bash"]
