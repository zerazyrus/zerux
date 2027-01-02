# What a build machine needs before Zerux is tested and bundled there. releasezera (release.toml)
# sources this at the root of the repository, in bash on every system, with $TARGET and $STEP
# (build or test) set: what it exports reaches the tests and the bundler.

# Unpacks the archive at $1, whose SHA-256 is $2, and puts its folder $3 on PATH. It stays with the
# compiled crates, so the next build finds it there.
tool() {
  local folder=$PWD/target/tools/$2
  if [ ! -d "$folder" ]; then
    rm -rf "$folder.new"
    mkdir -p "$folder.new"
    curl -fsSL --retry 5 -o "$folder.archive" "$1"
    [ "$(openssl dgst -sha256 -r "$folder.archive" | cut -d' ' -f1)" = "$2" ] || { echo "$1 is not the file it was" >&2; return 1; }
    case $1 in
      # Not as the app it is: macOS lets nobody change one that has run, not even the next build.
      *.tar.gz) tar xzf "$folder.archive" --strip-components 2 -C "$folder.new" ;;
      # Git's own tar reads no zip files, and there is no unzip.
      *) /c/Windows/System32/tar.exe xf "$folder.archive" -C "$folder.new" ;;
    esac
    rm "$folder.archive"
    mv "$folder.new" "$folder"
  fi
  export PATH="$folder/$3:$PATH"
}
cmake=https://github.com/Kitware/CMake/releases/download/v4.5.2/cmake-4.5.2

# What a debugger would show of the tests makes most of the compiled crates, and releasezera throws
# them all away above 20 GB: every build would then start from nothing.
export CARGO_PROFILE_DEV_DEBUG=0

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
    # The linker of Visual Studio takes more memory than the machine has for as many tests at once as
    # there are processors.
    [ "$STEP" != test ] || export CARGO_BUILD_JOBS=3
    tool $cmake-windows-arm64.zip 696fd67ef8458fa2884e2f04062045d042be4cd6eff7340bb1103dda5cdeca81 cmake-4.5.2-windows-arm64/bin
    # The agents of the tests are Python programs, and so is the list of licenses.
    export PYTHONUTF8=1
    tool https://api.nuget.org/v3-flatcontainer/pythonarm64/3.14.2/pythonarm64.3.14.2.nupkg \
      055ad09035354794578959eefc6a948ebe12b1d0f3e8ba31b59e01c5909ebcad tools
    cp -f "$(command -v python)" "$(dirname "$(command -v python)")/python3.exe"
    # The speech recognizer is C++, whose library a new Windows does not have. The installer puts it
    # beside the app (app/tauri.release.windows.conf.json), with the two it needs itself.
    redist=("/c/Program Files (x86)/Microsoft Visual Studio"/*/*/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT)
    mkdir -p app/gen
    cp "${redist[-1]}"/{msvcp140,vcruntime140,vcruntime140_1}.dll app/gen/
    ;;
  *-apple-*)
    tool $cmake-macos-universal.tar.gz 55d0cc30ab949dfa074a84cce5b90b45554ed035e032cd6470bc8dae09e86778 Contents/bin
    # The app cannot be signed around an unsigned `zerux-cli`, and only arm64 links come signed.
    export CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS="-C link-arg=-Wl,-adhoc_codesign"
    ;;
esac

pnpm="npx --yes $(node -p 'require("./ui/package.json").packageManager')"
(cd ui && $pnpm install --frozen-lockfile)
(cd ui/apps/web && ZERUX_WEB_SOURCEMAP=0 $pnpm build)
python3 scripts/crate-licenses.py
