#!/bin/sh
# An X server for one tool that draws with the computer's GPU: Xwayland as
# a window of its own on a Wayland desktop (a Raspberry Pi's, say). Xvfb
# has no GPU to offer, and a GPU's driver will not draw to it. Takes what
# the rig gives Xvfb: name it in AIRSPLICE_TEST_XVFB.
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}" WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-wayland-0}"
display=$1
shift
size=1920x1080
while [ $# -gt 0 ]; do
  case $1 in
    -screen)
      size=${3%x*}
      shift 3
      ;;
    *) shift ;;
  esac
done
exec Xwayland "$display" -geometry "$size" -nolisten tcp -noreset -ac
