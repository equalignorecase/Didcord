#!/bin/bash
# Wrap an already signed staging directory in a drag-to-Applications disk image.
set -euo pipefail

payload=${1:?Expected a directory containing Didcord.app}
output=${2:?Expected an output .dmg path}
test -d "$payload/Didcord.app/Contents/MacOS"

temporary=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/didcord-dmg.XXXXXX")
mount_point="$temporary/mount"
cleanup() {
  if [[ -d "$mount_point" ]]; then
    hdiutil detach "$mount_point" -force >/dev/null 2>&1 || true
  fi
  rm -rf "$temporary/stage"
  rmdir "$mount_point" "$temporary" 2>/dev/null || true
}
trap cleanup EXIT

mkdir "$temporary/stage"
ditto "$payload/Didcord.app" "$temporary/stage/Didcord.app"
cp "$payload"/LICENSE-* "$payload/THIRD_PARTY_NOTICES.md" "$temporary/stage/"
ln -s /Applications "$temporary/stage/Applications"

# hdiutil intermittently reports "Resource busy" on hosted runners.
for attempt in 1 2 3; do
  if hdiutil create -volname Didcord -srcfolder "$temporary/stage" \
    -fs HFS+ -format UDZO -ov "$output"; then
    break
  fi
  [[ "$attempt" != 3 ]] || exit 1
  sleep 5
done

# Check the shipped copy, not only the staged one.
hdiutil verify "$output"
mkdir "$mount_point"
hdiutil attach "$output" -readonly -nobrowse -noautoopen -mountpoint "$mount_point" >/dev/null
codesign --verify --deep --strict "$mount_point/Didcord.app"
diff -r "$payload/Didcord.app" "$mount_point/Didcord.app"
test "$(readlink "$mount_point/Applications")" = /Applications
hdiutil detach "$mount_point" >/dev/null || hdiutil detach "$mount_point" -force >/dev/null
