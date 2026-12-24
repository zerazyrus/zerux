#!/bin/bash
# Installs the built app on one of GitHub's Windows or Linux machines, starts it and checks that its
# window came up and its page signed in to the server. Screenshots go to <shots>.
#
#   scripts/smoke-installed.sh <folder with the installers> <shots>
set -euo pipefail
out=$(cd "$1" && pwd)
mkdir -p "$2"
shots=$(cd "$2" && pwd)
data=$(mktemp -d)

# The page has signed in once the server keeps a session for it.
wait_until_up() {
  for _ in $(seq 60); do
    if [ -f "$data/port" ] && curl -sf "http://127.0.0.1:$(cat "$data/port")/" >/dev/null; then
      sleep 15
      kill -0 "$1" || { echo "the app ended" >&2; return 1; }
      return 0
    fi
    sleep 1
  done
  echo "the server never answered" >&2
  ls -la "$data" >&2
  return 1
}

if [ "${RUNNER_OS:-}" = Windows ]; then
  # NSIS takes its switch as written; MSYS would turn it into a path.
  MSYS_NO_PATHCONV=1 "$out/Zerux-windows-x64-setup.exe" /S
  app="$(cygpath "$LOCALAPPDATA")/Zerux/zerux.exe"
  [ -f "$app" ] || { echo "not installed at $app" >&2; ls "$(cygpath "$LOCALAPPDATA")" >&2; exit 1; }
  ZERUX_DATA_DIR="$(cygpath -w "$data")" "$app" >"$shots/windows.log" 2>&1 &
  result=0
  wait_until_up $! || result=1
  powershell -NoProfile -Command "
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    \$area = [System.Windows.Forms.SystemInformation]::VirtualScreen
    \$image = New-Object System.Drawing.Bitmap \$area.Width, \$area.Height
    [System.Drawing.Graphics]::FromImage(\$image).CopyFromScreen(\$area.Location, [System.Drawing.Point]::Empty, \$area.Size)
    \$image.Save('$(cygpath -w "$shots/windows.png")')"
  taskkill //F //IM zerux.exe >/dev/null || true
  cat "$shots/windows.log"
  exit $result
fi

start() { # name, program
  rm -rf "${data:?}"/*
  echo "== $1"
  ZERUX_DATA_DIR="$data" "$2" >"$shots/$1.log" 2>&1 &
  local pid=$! result=0
  wait_until_up $pid || result=1
  import -window root "$shots/$1.png"
  kill $pid || true
  wait $pid || true
  cat "$shots/$1.log"
  return $result
}
if [ -z "${DISPLAY:-}" ]; then
  exec xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session -- "$0" "$out" "$shots"
fi
chmod +x "$out/Zerux-linux-x64.AppImage"
start appimage "$out/Zerux-linux-x64.AppImage"
sudo apt-get install -y "$out/Zerux-linux-x64.deb"
start deb /usr/bin/zerux
