#!/usr/bin/env bash
# Run the toy windowed inside a private headless mutter and play rd.py's input
# through mutter's RemoteDesktop (compositor -> wl_seat -> winit), as the drive
# runner does. Run under dbus-run-session. $1 = trace out.
set -u
OUT=$1
HERE=/home/primary/Projects/forks/headless-scratch
BIN=/home/primary/Projects/forks/iced-headless/target/debug/headless_loop
RT=$(mktemp -d)
chmod 700 "$RT"
export XDG_RUNTIME_DIR=$RT
mutter --headless --no-x11 --virtual-monitor 1024x768 --wayland-display=wb-toy-0 >"$RT/mutter.log" 2>&1 &
MP=$!
for _ in $(seq 100); do [ -S "$RT/wb-toy-0" ] && break; sleep 0.1; done
sleep 1
python3 "$HERE/rd.py" 2 >"$HERE/rd.log" 2>&1 &
RP=$!
sleep 0.5
WAYLAND_DISPLAY=wb-toy-0 "$BIN" windowed "$OUT" >"$RT/toy.log" 2>&1 &
TP=$!
wait $RP
for _ in $(seq 50); do kill -0 $TP 2>/dev/null || break; sleep 0.1; done
kill $TP 2>/dev/null && echo "toy did not exit; killed"
kill $MP 2>/dev/null
echo "--- toy log"; tail -5 "$RT/toy.log"
rm -rf "$RT"
