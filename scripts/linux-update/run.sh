#!/bin/sh
# In the container, in a desktop session: install the channel's Desktop as a user would, then drive its update.
set -eu
# Under the settings' former names too: the installer the service has, or the app it installs, may know no others.
export HAARNESS_PRODUCT=desktop HAARNESS_RELEASE_URL="$HAARNESS_RELEASE_SERVICE" HAARNESS_CHANNEL="${CHANNEL:-stable}" \
  HAARNESS_VERSION="${FROM_VERSION:-latest}"
curl -fsSL "$HAARNESS_RELEASE_SERVICE/install.sh" | sh 2>&1 | tail -3
unset HAARNESS_PRODUCT HAARNESS_RELEASE_URL HAARNESS_CHANNEL HAARNESS_VERSION
file "$HOME"/.local/bin/*.AppImage
ldconfig -p | grep -q 'libfuse\.so\.2' || echo "no libfuse2: the launcher runs the AppImage with APPIMAGE_EXTRACT_AND_RUN=1"
exec node /work/test/driver.mjs
