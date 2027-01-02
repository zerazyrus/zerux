# What a build machine needs before Zerux is tested and bundled there. releasezera (release.toml)
# sources this at the root of the repository, in bash on every system, with $TARGET set: what it
# exports reaches the tests and the bundler.

case $TARGET in
  *-linux-*)
    apt-get update -q
    apt-get install -yq --no-install-recommends python3 openssh-server openssh-client lsof \
      gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-alsa
    # WebKit records the microphone through GStreamer, and an AppImage brings its own. The bundler
    # would take every plugin there is.
    from=/usr/lib/x86_64-linux-gnu
    export GSTREAMER_PLUGINS_DIR=/tmp/gst/plugins GSTREAMER_HELPERS_DIR=/tmp/gst/helpers
    mkdir -p "$GSTREAMER_PLUGINS_DIR" "$GSTREAMER_HELPERS_DIR"
    for name in alsa app audioconvert audioresample autodetect coreelements interleave playback pulseaudio volume; do
      cp "$from/gstreamer-1.0/libgst$name.so" "$GSTREAMER_PLUGINS_DIR/"
    done
    cp "$from/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner" "$GSTREAMER_HELPERS_DIR/"
    ;;
  *-windows-*)
    # The agents of the tests are Python programs. It stays with the compiled crates.
    python=$PWD/target/python-3.14.2
    if [ ! -f "$python/python.exe" ]; then
      rm -rf "$python" "$python.zip"
      curl -fsSL --retry 5 -o "$python.zip" https://api.nuget.org/v3-flatcontainer/pythonarm64/3.14.2/pythonarm64.3.14.2.nupkg
      echo "055ad09035354794578959eefc6a948ebe12b1d0f3e8ba31b59e01c5909ebcad  $python.zip" | sha256sum -c -
      unzip -q "$python.zip" 'tools/*' -d "$python.new"
      mv "$python.new/tools" "$python"
      cp "$python/python.exe" "$python/python3.exe"
      rm -r "$python.zip" "$python.new"
    fi
    export PATH="$python:$PATH"
    ;;
  x86_64-apple-darwin)
    # The app cannot be signed around an unsigned `zerux-cli`, and only arm64 links come signed.
    export CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS="-C link-arg=-Wl,-adhoc_codesign"
    ;;
esac

pnpm="npx --yes $(node -p 'require("./ui/package.json").packageManager')"
(cd ui && $pnpm install --frozen-lockfile)
(cd ui/apps/web && ZERUX_WEB_SOURCEMAP=0 $pnpm build)
python3 scripts/crate-licenses.py
