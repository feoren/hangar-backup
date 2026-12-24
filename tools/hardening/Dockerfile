# What the hardening tests run in: the toolchain of rust-toolchain.toml, a FAT formatter, sshfs and
# an SSH server. Only tools/hardening/run.sh builds it.
FROM rust:1.100.0
RUN apt-get update \
 && apt-get install -y --no-install-recommends dosfstools sshfs openssh-server openssh-client \
 && rm -rf /var/lib/apt/lists/*
