#!/bin/sh
# Makes a Raspberry Pi with its desktop ready to run the rig, once, without
# installing anything or asking for a password: `system-test remote <host>
# setup-pi` runs it there.
#
# The rig wants a sound server of its own and an X server for each tool.
# The sound server's packages are fetched and unpacked beside the rig, not
# installed, so the Pi's own sound is left as it is. The X servers are
# Xwayland windows on the desktop (xwayland.sh), which draw with the GPU.
# What the rig is to use is written to `env`, which `remote` reads.
set -e
cd "$(dirname "$0")/.."
home=$PWD
command -v Xwayland >/dev/null || { echo "no Xwayland here: this is for a Pi running its desktop" >&2; exit 1; }
mkdir -p rt/debs
(cd rt/debs && apt-get download pulseaudio libasound2-plugins)
for deb in rt/debs/*.deb; do dpkg -x "$deb" rt; done
lib=$(ls -d "$home"/rt/usr/lib/*-linux-gnu | head -1)
modules=$(ls -d "$home"/rt/usr/lib/pulse-*/modules | head -1)
cat > rt/pulseaudio.sh <<END
#!/bin/sh
# PulseAudio from the packages unpacked here.
export LD_LIBRARY_PATH="$lib:$lib/pulseaudio:$modules\${LD_LIBRARY_PATH:+:\$LD_LIBRARY_PATH}"
exec "$home/rt/usr/bin/pulseaudio" -p "$modules" "\$@"
END
chmod +x rt/pulseaudio.sh helpers/xwayland.sh
cat > env <<END
AIRSPLICE_TEST_XVFB=$home/helpers/xwayland.sh
AIRSPLICE_TEST_PULSEAUDIO=$home/rt/pulseaudio.sh
ALSA_PLUGIN_DIR=$lib/alsa-lib
END
echo "ready: the rig here uses"
cat env
