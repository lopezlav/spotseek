#!/bin/bash
# Builds the checked-out code as "Spotseek Dev.app" and installs it in ~/Applications, next to
# the real Spotseek (which it does not touch). Use it as an installed app to try a branch.
#
#   scripts/install-dev.sh            build, install and open it
#   scripts/install-dev.sh --no-open  build and install only
#
# How it differs from Spotseek.app:
# - Its own name, bundle id and icon (blue, with a DEV tag), so the Dock and Cmd-Tab show which is which.
# - Its own data folder: ~/Library/Application Support/Spotseek Dev (settings, history, logs).
#   The first install copies the settings (download folder, Soulseek user name, so the password
#   comes from the same Keychain item) and the history of the real app.
# - No update check: the updater would replace it with the released version.
# - One Soulseek account can be online in one place only: do not download in both apps at once.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
NAME="Spotseek Dev"
ID="io.github.lopezlav.spotseek.dev"
DATA="$HOME/Library/Application Support/$NAME"
REAL_DATA="$HOME/Library/Application Support/Spotseek"
DEST="$HOME/Applications/$NAME.app"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/ui/Cargo.toml" | head -1)
SHA=$(git -C "$ROOT" rev-parse --short HEAD)
BRANCH=$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)
DIRTY=$(git -C "$ROOT" status --porcelain --untracked-files=no | grep -q . && echo "+changes" || true)

VERSION="$VERSION" "$ROOT/ui/package-mac.sh"

OUT="$ROOT/ui/target/$NAME.app"
rm -rf "$OUT"
cp -R "$ROOT/ui/target/Spotseek.app" "$OUT"

# The icon: the app icon in blue, with a DEV tag.
if command -v magick >/dev/null; then
  TMP=$(mktemp -d)
  magick "$ROOT/Icon.png" -modulate 100,110,155 \
    \( -size 230x96 xc:none -fill '#f7e81a' -stroke '#0b0b0b' -strokewidth 8 -draw "roundrectangle 4,4 226,92 14,14" \
       -font "$ROOT/ui/assets/Anton-Regular.ttf" -pointsize 72 -fill '#0b0b0b' -stroke none -gravity center -annotate +0+2 DEV \) \
    -gravity northwest -geometry +40+40 -composite "$TMP/icon.png"
  mkdir -p "$TMP/icon.iconset"
  for s in 16 32 128 256 512; do
    sips -z $s $s "$TMP/icon.png" --out "$TMP/icon.iconset/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z $d $d "$TMP/icon.png" --out "$TMP/icon.iconset/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$TMP/icon.iconset" -o "$OUT/Contents/Resources/icon.icns"
else
  echo "No ImageMagick (brew install imagemagick): the dev app keeps the normal icon."
fi

PLIST="$OUT/Contents/Info.plist"
pb() { /usr/libexec/PlistBuddy -c "$1" "$PLIST"; }
pb "Set :CFBundleName $NAME"
pb "Set :CFBundleDisplayName $NAME"
pb "Set :CFBundleIdentifier $ID"
pb "Set :CFBundleShortVersionString $VERSION-dev"
pb "Set :CFBundleVersion $VERSION-dev.$SHA"
pb "Add :SpotseekBuild string $BRANCH@$SHA$DIRTY"
pb "Add :LSEnvironment dict"
pb "Add :LSEnvironment:SPOTSEEK_CONFIG_DIR string $DATA"
pb "Add :LSEnvironment:SPOTSEEK_NO_UPDATE_CHECK string 1"
codesign --force --deep --sign - "$OUT"

# The first time: a copy of the real app's settings and history (so Explore knows what is
# already downloaded). They are copies: what the dev app writes does not reach the real app.
mkdir -p "$DATA"
for f in settings.json history.json; do
  if [ ! -e "$DATA/$f" ] && [ -e "$REAL_DATA/$f" ]; then
    cp "$REAL_DATA/$f" "$DATA/$f"
    echo "Copied $f of Spotseek to $DATA"
  fi
done

# Quit the dev app if it runs (only the dev app: it has its own bundle id).
osascript -e "tell application id \"$ID\" to quit" >/dev/null 2>&1 || true
for _ in $(seq 1 20); do pgrep -f "$DEST/Contents/MacOS/spotseek" >/dev/null || break; sleep 0.25; done

mkdir -p "$HOME/Applications"
rm -rf "$DEST"
ditto "$OUT" "$DEST"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST" >/dev/null 2>&1 || true
echo "Installed $DEST ($BRANCH@$SHA$DIRTY)"

if [ "${1:-}" != "--no-open" ]; then
  open "$DEST"
fi
