#!/usr/bin/env bash
# Regenerates the films. The tools do not use ffmpeg; it is only a
# convenient way to make known pictures.
#
# heavy.mp4: 10 s of 1920x1080 at 30 a second, H.264, with a 440 Hz tone.
# The whole picture is one colour that steps red, green, blue each second,
# under moving noise, so every frame is different and costs something to
# decode, and the colour says how far through it is.
set -euo pipefail
cd "$(dirname "$0")"
q=(-hide_banner -loglevel error -y)
C="color=c=red:s=1920x1080:r=30:d=1[a];color=c=lime:s=1920x1080:r=30:d=1[b];color=c=blue:s=1920x1080:r=30:d=1[c];[a][b][c]concat=n=3:v=1:a=0,loop=loop=3:size=90,trim=duration=10,noise=alls=12:allf=t,format=yuv420p[v]"
ffmpeg "${q[@]}" -f lavfi -i "sine=f=440:r=48000:d=10" -filter_complex "$C" -map "[v]" -map 0:a \
  -c:v libx264 -profile:v high -preset medium -b:v 3M -maxrate 4M -bufsize 6M -g 30 -bf 2 \
  -colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range tv \
  -c:a aac -ac 2 -b:a 96k -movflags +faststart heavy.mp4
