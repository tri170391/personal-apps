# Build with: docker buildx build --platform linux/arm64 --load -t aio-gpano-rootfs .
# This is a userspace image only; it is not a bootable VM or privileged container.
FROM --platform=linux/arm64 debian:trixie-slim
ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    LC_ALL=C.UTF-8 \
    HOME=/root

# Install the runtime tools with Debian's normal dependency resolution. The
# cleanup below deliberately removes only build-time package tooling and
# GUI/documentation data; it keeps every shared library required by Hugin.
RUN apt-get update && apt-get install -y --no-install-recommends \
      bash \
      ca-certificates \
      coreutils \
      findutils \
      gawk \
      grep \
      util-linux \
      sed \
      tar \
      gzip \
      hugin-tools \
      enblend \
      libimage-exiftool-perl \
    && mkdir -p /opt/aio-gpano /work /output /root \
    && dpkg-query -W -f='${binary:Package}\t${Version}\n' | sort > /opt/aio-gpano/packages.manifest \
    && rm -rf \
      /etc/apt \
      /etc/ca-certificates.conf \
      /etc/dbus-1 \
      /etc/dpkg \
      /etc/ssl \
      /etc/systemd \
      /usr/bin/apt \
      /usr/bin/apt-* \
      /usr/bin/dbus-* \
      /usr/bin/dpkg \
      /usr/bin/dpkg-* \
      /usr/bin/journalctl \
      /usr/bin/loginctl \
      /usr/bin/openssl \
      /usr/bin/sqv \
      /usr/bin/systemctl \
      /usr/bin/systemd-* \
      /usr/bin/timedatectl \
      /usr/bin/hostnamectl \
      /usr/bin/localectl \
      /usr/bin/busctl \
      /usr/bin/coredumpctl \
      /usr/bin/networkctl \
      /usr/bin/resolvectl \
      /usr/bin/userdbctl \
      /usr/lib/apt \
      /usr/lib/dbus-1.0 \
      /usr/lib/dpkg \
      /usr/lib/ssl \
      /usr/lib/systemd \
      /usr/lib/aarch64-linux-gnu/systemd \
      /usr/lib/sysusers.d \
      /usr/lib/tmpfiles.d \
      /usr/lib/binfmt.d \
      /usr/lib/modules-load.d \
      /usr/lib/udev \
      /usr/sbin/init \
      /usr/share/apt \
      /usr/share/ca-certificates \
      /usr/share/dbus-1 \
      /usr/share/dpkg \
      /usr/share/icons \
      /usr/share/mime \
      /usr/share/fonts \
      /usr/share/X11 \
      /usr/share/gtk-3.0 \
      /usr/share/hugin/xrc \
      /usr/share/hugin/data/celeste.model \
      /usr/share/bash-completion \
      /usr/share/zsh \
      /usr/share/info \
      /usr/share/man \
      /usr/share/gtk-doc \
      /usr/share/systemd \
      /var/cache/apt \
      /var/cache/fontconfig \
      /var/lib/apt \
      /var/lib/dbus \
      /var/lib/dpkg \
      /var/lib/systemd \
    && find /usr/share/doc -type f ! -name copyright -delete

COPY template.pto /opt/aio-gpano/template.pto
COPY smoke-test.sh /opt/aio-gpano/smoke-test.sh
RUN chmod 0755 /opt/aio-gpano/smoke-test.sh \
    && printf 'AIO GPano rootfs\\n' > /etc/aio-gpano-rootfs
WORKDIR /work
CMD ["/bin/bash"]
