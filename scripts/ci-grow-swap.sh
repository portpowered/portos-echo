#!/bin/sh
# Hosted runners have about 16 GB of RAM and 4 GB of swap. The release profile links echo-bridge with fat LTO
# and one codegen unit, and that link outgrew them: the runner was lost twice during it (v0.2.0, 2026-12-06).
# Grow swap so the link pages instead of starving the runner. Usage: ci-grow-swap.sh [GiB]
set -eu
size=${1:-24}
free -m
df -h /
sudo swapoff -a
sudo rm -f /swapfile /mnt/swapfile
sudo fallocate -l "${size}G" /swapfile
sudo chmod 600 /swapfile
sudo mkswap /swapfile > /dev/null
sudo swapon /swapfile
free -m
