ARG BASE
FROM ${BASE}
USER root
RUN rm -f /etc/apt/sources.list.d/* && printf "deb http://mirror.kakao.com/debian bookworm main\ndeb http://mirror.kakao.com/debian bookworm-updates main\n" > /etc/apt/sources.list && apt-get update -qq && apt-get install -y -qq --no-install-recommends xvfb xauth openbox wmctrl xdotool x11-utils imagemagick dbus-x11 at-spi2-core gir1.2-atspi-2.0 python3-gi tesseract-ocr tesseract-ocr-eng qemu-system-arm ipxe-qemu qemu-efi-aarch64 genisoimage lsof curl openssh-client procps fonts-dejavu-core >/dev/null && rm -rf /var/lib/apt/lists/*
