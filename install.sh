#!/bin/sh
# Install checksum-verified Pengby from Pengby Cloud: the CLI, then Desktop. No sudo required.
#   curl -fsSL https://pengby.com/install.sh | sh                      CLI and Desktop
#   curl -fsSL https://pengby.com/install.sh | sh -s -- --no-desktop   CLI only (or PENGBY_NO_DESKTOP=1)
#   curl -fsSL https://pengby.com/install-router.sh | sh               Pengby Router
#   curl -fsSL https://pengby.com/install-runner.sh | sh               Pengby Model Runner
# PENGBY_PRODUCT=cli, desktop, router or runner installs only that one (`pengby upgrade` installs the CLI this way).
# install-router.sh and install-runner.sh are this script with another default product: the Cloud changes only the
# next line.
set -eu
default_product=all
# Pengby was called Haarness first: a setting under its former name (HAARNESS_CHANNEL) counts where the new one is unset.
base=${PENGBY_RELEASE_URL:-${HAARNESS_RELEASE_URL:-https://pengby.com}}
channel=${PENGBY_CHANNEL:-${HAARNESS_CHANNEL:-stable}}
version=${PENGBY_VERSION:-${HAARNESS_VERSION:-latest}}
product=${PENGBY_PRODUCT:-${HAARNESS_PRODUCT:-$default_product}}
install_dir=${PENGBY_INSTALL_DIR:-${HAARNESS_INSTALL_DIR:-}}
desktop_dir=${PENGBY_DESKTOP_DIR:-${HAARNESS_DESKTOP_DIR:-}}
case "${PENGBY_NO_DESKTOP:-${HAARNESS_NO_DESKTOP:-0}}" in ''|0|false|no) no_desktop=0;; *) no_desktop=1;; esac
usage() {
  if [ "$default_product" = router ]; then
    cat <<'USAGE'
Install Pengby Router, the OpenAI-compatible model router you run yourself.

  curl -fsSL https://pengby.com/install-router.sh | sh

PENGBY_CHANNEL        stable (default) or preview
PENGBY_VERSION        a published version (default: latest)
PENGBY_INSTALL_DIR    where pengby-router goes (default ~/.local/bin)
USAGE
    return
  fi
  if [ "$default_product" = runner ]; then
    cat <<'USAGE'
Install Pengby Model Runner, which runs open models on your own Mac or GPU.

  curl -fsSL https://pengby.com/install-runner.sh | sh

PENGBY_CHANNEL        stable (default) or preview
PENGBY_VERSION        a published version (default: latest)
PENGBY_INSTALL_DIR    where pengby-runner goes (default ~/.local/bin)
USAGE
    return
  fi
  cat <<'USAGE'
Install Pengby: the CLI, then Desktop (macOS, and Linux with a graphical session).

  curl -fsSL https://pengby.com/install.sh | sh -s -- [--no-desktop]

  --no-desktop   Install only the CLI (or set PENGBY_NO_DESKTOP=1)

PENGBY_PRODUCT        cli, desktop, router or runner: install only that one
PENGBY_CHANNEL        stable (default) or preview
PENGBY_VERSION        a published version (default: latest)
PENGBY_INSTALL_DIR    the folder for commands (default ~/.local/bin), or Desktop's with PENGBY_PRODUCT=desktop
PENGBY_DESKTOP_DIR    the Desktop folder (macOS: /Applications when writable, else ~/Applications;
                      Linux: ~/.local/bin)
USAGE
}
for argument in "$@"; do
  case "$argument" in
    --no-desktop) no_desktop=1;;
    -h|--help) usage; exit 0;;
    *) echo "Unknown option: $argument" >&2; usage >&2; exit 1;;
  esac
done
# A user name would move the host: curl sends `http://localhost:@example.com` to example.com.
case "$base" in *@*|*\\*) echo 'Release URL cannot hold a user name, a password or a backslash.' >&2; exit 1;; esac
case "$base" in https://*|http://127.0.0.1:*|http://localhost:*) ;; *) echo 'Release URL requires HTTPS (HTTP is allowed only on loopback).' >&2; exit 1;; esac
case "$channel" in stable|preview) ;; *) echo 'Invalid release channel' >&2; exit 1;; esac
case "$version" in *[!a-zA-Z0-9._+-]*|'') echo 'Invalid release version' >&2; exit 1;; esac
case "$product" in all|cli|desktop|router|runner) ;; *) echo 'Invalid product' >&2; exit 1;; esac
case "$(uname -s)" in Darwin) os=macos;; Linux) os=linux;; *) echo 'Use install.ps1 on Windows' >&2; exit 1;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64;; x86_64|amd64) arch=x64;; *) echo 'Unsupported architecture' >&2; exit 1;; esac

default_desktop_dir() {
  if [ "$os" = linux ]; then
    printf '%s\n' "$HOME/.local/bin"
  # An app already in ~/Applications is updated where it is; otherwise /Applications when this user may write there.
  elif [ ! -d "$HOME/Applications/Pengby.app" ] && [ ! -d "$HOME/Applications/Haarness.app" ] && [ -d /Applications ] && [ -w /Applications ]; then
    printf '/Applications\n'
  else
    printf '%s\n' "$HOME/Applications"
  fi
}

# The programs of a Desktop running on this Mac, as `pid folder app`, where the app is Pengby.app or Haarness.app in
# that folder (`ps` names a macOS process by its full path). An app that updated itself keeps the name it had.
desktops() {
  ps -axo pid=,comm= 2>/dev/null | awk '{
    pid = $1; sub(/^ *[0-9]+ +/, "")
    if (match($0, /\/(Pengby|Haarness)\.app\/Contents\/MacOS\/(Pengby|Haarness)$/)) {
      path = substr($0, 1, RSTART - 1); app = substr($0, RSTART + 1); sub(/\/.*/, "", app); print pid "\t" path "\t" app
    }
  }'
}

# The process ids of a Desktop running from the copy in this folder.
running_desktop() {
  desktops | awk -F '\t' -v folder="$1" '$2 == folder { print $1 }'
}

# The other copies of the app a Desktop runs from (one opened from a disk image or from Downloads): the path of each.
other_desktops() {
  desktops | awk -F '\t' -v folder="$1" '$2 != folder { print $2 "/" $3 }' | sort -u
}

# FUSE 2 mounts an AppImage; Ubuntu has not installed it by default since 22.04.
has_fuse2() {
  { ldconfig -p || /sbin/ldconfig -p; } 2>/dev/null | grep -q 'libfuse\.so\.2'
}

# Installs one product into one folder. A subshell, so `exit` and the staging cleanup stay inside it: a failed
# Desktop install leaves the CLI that was just installed.
install_product() (
  set -e
  product=$1 destination=$2 running=
  # name: the file installed; former: the name it had, which goes on leading to it (empty: it never had another);
  # title: what messages call it.
  case "$product:$os" in
    cli:*) kind=binary; name=pengby; former=haarness; title=Pengby;;
    router:*) kind=binary; name=pengby-router; former=haarness-router; title='Pengby Router';;
    runner:*) kind=binary; name=pengby-runner; former=; title='Pengby Model Runner';;
    desktop:macos) kind=zip; name=Pengby.app; former=Haarness.app; title='Pengby Desktop';;
    desktop:linux) kind=AppImage; name=Pengby.AppImage; former=Haarness.AppImage; title='Pengby Desktop';;
  esac
  mkdir -p "$destination"
  # Stage on the destination filesystem: final rename is atomic for CLI/AppImage.
  stage=$(mktemp -d "$destination/.pengby-install.XXXXXXXX")
  trap 'rm -rf "$stage"' EXIT HUP INT TERM
  url="${base%/}/api/v1/releases/$channel/$product/download?os=$os&arch=$arch&kind=$kind"
  if [ "$version" != latest ]; then
    # All other allowed version characters are URL-unreserved. A literal + in
    # SemVer build metadata must not be decoded as a space by the query parser.
    encoded_version=$(printf '%s' "$version" | sed 's/+/%2B/g')
    url="$url&version=$encoded_version"
  fi
  # A progress bar on a terminal (stderr stays one even under `curl ... | sh`); quiet in scripts and logs.
  progress=--silent
  if [ -t 2 ]; then
    progress=--progress-bar
    case "$product" in cli) label='Pengby CLI';; *) label=$title;; esac
    printf 'Downloading %s for %s %s...\n' "$label" "$os" "$arch" >&2
  fi
  # Downloads $1 to $stage/payload (headers in $stage/headers, HTTP status in $status) in up to three tries; false
  # when all three were interrupted. A try after an interruption asks for only the rest (-C -); If-Range with the
  # file's ETag has the server send its current file whole instead if that changed meanwhile, which curl refuses
  # (33), so the try after that starts over. A response with no ETag cannot be continued: its partial file is dropped.
  download() {
    etag='' try=1
    while :; do
      if status=$(curl "$progress" --show-error --connect-timeout 20 --max-time 900 --proto '=https,http' -C - -H "If-Range: $etag" "$1" -D "$stage/headers" -o "$stage/payload" -w '%{http_code}'); then
        case "$status" in 5??) rm -f "$stage/payload" "$stage/headers"; etag='';; *) return 0;; esac
      elif [ $? -eq 33 ]; then
        rm -f "$stage/payload" "$stage/headers"; etag=''
      else
        etag=$(awk 'tolower($1)=="etag:" {gsub("\r", "", $2); print $2}' "$stage/headers" 2>/dev/null) || etag=''
        [ -n "$etag" ] || rm -f "$stage/payload"
      fi
      [ "$try" -lt 3 ] || return 1
      try=$((try + 1))
      echo "The download was interrupted; trying again ($try of 3)..." >&2
      sleep 2
    done
  }
  # Asked with HEAD, the service names the file's checksum, version and, in Content-Location, its address on the
  # release domain, which serves it from Cloudflare's edge. Without that address (an older service, one that
  # refuses HEAD) or when the edge does not deliver, the file comes from the service itself.
  edge=''
  if curl --silent --fail --head --connect-timeout 20 --max-time 60 --proto '=https,http' "$url" -D "$stage/resolved" -o /dev/null; then
    edge=$(awk 'tolower($1)=="content-location:" {gsub("\r", "", $2); print $2}' "$stage/resolved")
    case "$edge" in
      https://*) ;;
      # Plain HTTP only from a loopback service, which is all the check at the top lets through (tests).
      http://127.0.0.1:*|http://localhost:*) case "$base" in http://*) ;; *) edge='';; esac;;
      *) edge='';;
    esac
  fi
  headers="$stage/resolved" status=''
  [ -z "$edge" ] || download "$edge" || status=''
  case "$status" in
    200|206|416) ;;
    *)
      [ -z "$edge" ] || echo 'The release download site did not deliver; downloading from the release service instead.' >&2
      rm -f "$stage/payload" "$stage/headers"
      headers="$stage/headers"
      download "$url" || { echo 'Could not reach the Pengby release service; installation left unchanged.' >&2; exit 1; };;
  esac
  case "$status" in
    # 206 and 416 answer a try that continued; the checksum below covers the whole file.
    200|206|416) ;;
    404)
      if [ "$version" = latest ]; then echo "No $channel release of Pengby $product for $os $arch yet; installation left unchanged." >&2
      else echo "Pengby $product $version is not on the $channel channel for $os $arch; installation left unchanged." >&2; fi
      exit 1;;
    *) echo "The Pengby release service answered HTTP $status; installation left unchanged." >&2; exit 1;;
  esac
  # The checksum and version come from the service, whichever server sent the bytes.
  expected=$(awk 'tolower($1)=="x-content-sha256:" {gsub("\r", "", $2); print $2}' "$headers")
  # A service of either name: a current one sends the version under both.
  released=$(awk 'tolower($1)=="x-pengby-version:" || tolower($1)=="x-haarness-version:" {gsub("\r", "", $2); print $2; exit}' "$headers")
  case "$expected" in *[!a-f0-9]*|'') echo 'Missing or invalid SHA-256' >&2; exit 1;; esac
  [ ${#expected} -eq 64 ] || { echo 'Invalid SHA-256 length' >&2; exit 1; }
  if command -v sha256sum >/dev/null 2>&1; then actual=$(sha256sum "$stage/payload" | cut -d ' ' -f 1); else actual=$(shasum -a 256 "$stage/payload" | cut -d ' ' -f 1); fi
  [ "$actual" = "$expected" ] || { echo 'Checksum mismatch; installation left unchanged.' >&2; exit 1; }
  [ -n "$released" ] || { echo 'Missing release version' >&2; exit 1; }
  if [ "$version" != latest ] && [ "$released" != "$version" ]; then echo 'Release version mismatch' >&2; exit 1; fi
  # Clear quarantine only on the verified installation payload.
  # Pin the system utility; Python packages also sometimes provide an incompatible xattr.
  clear_quarantine() {
    if [ "$os" = macos ]; then
      /usr/bin/xattr -dr com.apple.quarantine "$1" || {
        echo 'Could not clear download quarantine; installation left unchanged.' >&2
        exit 1
      }
    fi
  }
  # Without quarantine Gatekeeper does not ask about a developer signature; what macOS still needs (on Apple
  # silicon) is a valid signature of any kind, so a copy whose signature does not verify is signed here, ad hoc,
  # keeping its entitlements and hardened runtime.
  ensure_signature() {
    if [ "$os" = macos ] && ! codesign --verify --deep --strict "$1" >/dev/null 2>&1; then
      codesign --force --deep --sign - --preserve-metadata=entitlements,requirements,flags,runtime "$1" >/dev/null 2>&1 &&
        codesign --verify --deep --strict "$1" >/dev/null 2>&1 ||
        { echo 'The download has no valid signature and could not be signed here; installation left unchanged.' >&2; exit 1; }
    fi
  }
  # Puts `former` beside `name` as a link to it, atomically. $stage/link is on the same file system.
  link_former() {
    ln -s "$name" "$stage/link"
    mv -f "$stage/link" "$destination/$former"
  }
  # A release from before the new name (one asked for by version) is installed under the name it knows itself by, so
  # that its own upgrades replace it; the new name is the link then.
  swap_names() { swapped=$name name=$former former=$swapped; }
  if [ "$product:$os" = desktop:macos ]; then
    ditto -x -k "$stage/payload" "$stage/app"
    [ -d "$stage/app/$name" ] || swap_names
    [ -d "$stage/app/$name" ] || { echo 'Invalid Desktop archive' >&2; exit 1; }
    clear_quarantine "$stage/app/$name"
    ensure_signature "$stage/app/$name"
    # A Desktop open from this copy would be left running on deleted files. It quits as ⌘Q has it quit (asking
    # about unsaved file edits first) and opens again once the new copy is in place; one that stays open is
    # left as it was.
    running=$(running_desktop "$destination")
    if [ -n "$running" ]; then
      echo 'Closing Pengby Desktop to update it; it opens again when done.'
      kill -TERM $running 2>/dev/null || true
      # Up to a minute (tests wait less), looking every half second.
      wait_for=${PENGBY_DESKTOP_QUIT_SECONDS:-${HAARNESS_DESKTOP_QUIT_SECONDS:-60}}
      case "$wait_for" in ''|*[!0-9]*) wait_for=60;; esac
      waited=0
      while [ -n "$(running_desktop "$destination")" ]; do
        if [ "$waited" -ge $((wait_for * 2)) ]; then
          echo 'Pengby Desktop is still open, so it was left as it was; close it and run this again.' >&2
          exit 1
        fi
        sleep 0.5
        waited=$((waited + 1))
      done
    fi
    # Keep the old app recoverable until the replacement is in place: a copy under either name is the same app.
    # Neither name is followed where it is a link (made below, by an earlier run): only links are replaced then.
    had_former=0 previous=
    for app in "$name" "$former"; do
      if [ -L "$destination/$app" ]; then
        [ "$app" = "$name" ] || had_former=1
        rm -f "$destination/$app"
      elif [ -e "$destination/$app" ]; then
        [ "$app" = "$name" ] || had_former=1
        mkdir -p "$stage/previous"
        mv "$destination/$app" "$stage/previous/$app"
        previous=$app
      fi
    done
    if ! mv "$stage/app/$name" "$destination/$name"; then
      for app in "$name" "$former"; do
        [ ! -e "$stage/previous/$app" ] || mv "$stage/previous/$app" "$destination/$app"
      done
      [ -z "$running" ] || [ -z "$previous" ] || open "$destination/$previous" >/dev/null 2>&1 || true
      exit 1
    fi
    # What was set up with the app under its former name (Chrome's connection, schedules, a command on PATH) names
    # programs inside it: that path goes on leading to them.
    [ "$had_former" = 0 ] || link_former || echo "Could not make $destination/$former a link to $name." >&2
  else
    chmod 755 "$stage/payload"
    clear_quarantine "$stage/payload"
    # The CLI, the router and the runner are programs: signed if need be, then run once to show they start here.
    if [ "$kind" = binary ]; then
      ensure_signature "$stage/payload"
      if ! actual_version=$("$stage/payload" --version 2>"$stage/error"); then
        echo "The downloaded $title does not run on this system; installation left unchanged." >&2
        cat "$stage/error" >&2
        [ "$os" != linux ] || echo "$title for Linux needs glibc 2.17 or newer; musl systems such as Alpine are not supported yet." >&2
        exit 1
      fi
      [ -z "$former" ] || [ "$actual_version" != "$former $released" ] || swap_names
      [ "$actual_version" = "$name $released" ] || { echo "Binary version mismatch: $actual_version" >&2; exit 1; }
    fi
    mv -f "$stage/payload" "$destination/$name"
    # The command answers to its former name as well; an AppImage only where one was there under it.
    if [ -n "$former" ] && { [ "$kind" = binary ] || [ -e "$destination/$former" ] || [ -L "$destination/$former" ]; }; then
      link_former || echo "Could not make $destination/$former a link to $name." >&2
    fi
  fi
  # The AppImage gets what the .deb gives: a pengby-desktop command, a menu
  # entry with its icon, and the pengby:// and haarness:// link handler. Without
  # FUSE 2 the command has the AppImage unpack itself to run, which starts more slowly.
  install_linux_launcher() {
    data=${XDG_DATA_HOME:-$HOME/.local/share}
    launcher="$destination/pengby-desktop"
    quoted=$(printf '%s' "$destination/$name" | sed "s/'/'\\\\''/g")
    cat > "$stage/launcher" <<LAUNCHER
#!/bin/sh
if ! { { ldconfig -p || /sbin/ldconfig -p; } 2>/dev/null | grep -q 'libfuse\.so\.2'; }; then
  export APPIMAGE_EXTRACT_AND_RUN=1
fi
exec '$quoted' "\$@"
LAUNCHER
    chmod 755 "$stage/launcher"
    mv -f "$stage/launcher" "$launcher"
    # icon: the picture's name in the AppImage, which is also the class of its windows.
    icon=pengby-desktop class=pengby-desktop
    # Extracting files from an AppImage needs no FUSE.
    if (cd "$stage" && "$destination/$name" --appimage-extract 'usr/share/icons/*' >/dev/null 2>&1); then
      for class in haarness-desktop pengby-desktop; do
        found=$(find "$stage/squashfs-root/usr/share/icons" -name "$class.png" 2>/dev/null | sort -V | tail -n 1)
        [ -z "$found" ] || break
      done
      if [ -n "$found" ]; then
        mkdir -p "$data/icons"
        cp "$found" "$data/icons/pengby-desktop.png"
        icon="$data/icons/pengby-desktop.png"
      fi
    fi
    exec_path=$(printf '%s' "$launcher" | sed 's/[\\"`$]/\\&/g')
    mkdir -p "$data/applications"
    cat > "$stage/pengby-desktop.desktop" <<ENTRY
[Desktop Entry]
Type=Application
Name=Pengby
Comment=Pengby Agent, the open-source AI agent for code, research and everyday work.
Exec="$exec_path" %U
Icon=$icon
Terminal=false
Categories=Development;
MimeType=x-scheme-handler/pengby;x-scheme-handler/haarness;
StartupWMClass=$class
ENTRY
    mv -f "$stage/pengby-desktop.desktop" "$data/applications/pengby-desktop.desktop"
    # The former command goes on working, and the menu shows one app: this script wrote the other entry and its icon.
    if [ -e "$destination/haarness-desktop" ] || [ -L "$destination/haarness-desktop" ]; then
      ln -s pengby-desktop "$stage/launcher-link"
      mv -f "$stage/launcher-link" "$destination/haarness-desktop"
    fi
    rm -f "$data/applications/haarness-desktop.desktop" "$data/icons/haarness-desktop.png"
    if command -v update-desktop-database >/dev/null 2>&1; then
      update-desktop-database "$data/applications" >/dev/null 2>&1 || true
    fi
  }
  [ "$product:$os" != desktop:linux ] || install_linux_launcher
  case "$product" in router|runner) installed=$title;; *) installed=Pengby;; esac
  printf 'Installed %s %s: %s/%s\n' "$installed" "$released" "$destination" "$name"
  if [ "$kind" = binary ]; then
    run=$name
    case ":$PATH:" in *":$destination:"*) ;; *) run="$destination/$name"; printf 'Add to your shell profile: export PATH="%s:$PATH"\n' "$destination";; esac
    [ "$product" != router ] ||
      printf 'Run %s to start it with the provider keys in your environment; its dashboard is at http://127.0.0.1:8080/ui\n' "$run"
    [ "$product" != runner ] ||
      printf 'Download a first model with %s pull qwen3:4b, or see them all at https://pengby.com/models/local\n' "$run"
  elif [ "$os" = linux ]; then
    printf 'Start Pengby from your applications menu, or run %s/pengby-desktop.\n' "$destination"
    has_fuse2 || echo 'Installing FUSE 2 (libfuse2; libfuse2t64 on Ubuntu 24.04 and later) lets it start faster.'
  elif [ -n "$running" ] && open "$destination/$name" >/dev/null 2>&1; then
    echo 'Pengby Desktop is open again.'
  else
    printf 'Open %s/%s to launch Desktop.\n' "$destination" "$name"
  fi
  # A Desktop open from another copy of another version stays that version, and opening Pengby may just bring it
  # to the front.
  if [ "$product:$os" = desktop:macos ]; then
    other_desktops "$destination" | while IFS= read -r other; do
      other_version=$(plutil -extract CFBundleShortVersionString raw -o - "$other/Contents/Info.plist" 2>/dev/null) || other_version=
      [ "$other_version" != "$released" ] || continue
      printf 'Pengby Desktop %s is also open, from %s: quit it to use %s.\n' "${other_version:-of another version}" "$other" "$released"
    done
  fi
)

case "$product" in
  cli|router|runner) install_product "$product" "${install_dir:-$HOME/.local/bin}";;
  desktop) install_product desktop "${install_dir:-$(default_desktop_dir)}";;
  all)
    install_product cli "${install_dir:-$HOME/.local/bin}"
    retry="curl -fsSL ${base%/}/install.sh | PENGBY_PRODUCT=desktop sh"
    if [ "$no_desktop" = 1 ]; then
      :
    elif [ "$os" = linux ] && [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
      echo "No graphical session, so Pengby Desktop was not installed. To add it on a desktop: $retry"
    else
      # The CLI is installed whatever happens to Desktop; a Desktop failure is reported, not fatal.
      set +e
      install_product desktop "${desktop_dir:-$(default_desktop_dir)}"
      desktop_status=$?
      set -e
      [ "$desktop_status" -eq 0 ] || echo "Pengby Desktop was not installed (the CLI is). To retry: $retry" >&2
    fi;;
esac
