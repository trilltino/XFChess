#!/usr/bin/env bash
# Installs the debug APK on the running emulator, starts the game and waits for its main
# menu. Fails when a system is skipped or fails (the game logs those as [RECOVERED] and
# carries on, which is how a blank menu once went unnoticed), when the app dies, or when
# the menu does not appear in time.
#
# Usage: android_menu_smoke.sh <apk> [seconds]
set -euo pipefail

apk="$1"
limit="${2:-300}"
package="com.trilltino.xfchess"
log="$(mktemp)"

adb install -r "$apk"
adb logcat -c
adb shell am start -n "$package/.MainActivity"

deadline=$((SECONDS + limit))
while (( SECONDS < deadline )); do
  sleep 5
  adb logcat -d -v time > "$log" || true
  if grep -q "\[RECOVERED\]" "$log"; then
    echo "A system failed or was skipped:"
    grep "\[RECOVERED\]" "$log" | head -20
    exit 1
  fi
  if grep -q "\[MAIN_MENU\] menu shown" "$log"; then
    echo "The main menu appeared."
    # Run a little longer: a skipped menu system shows up in the frames after this.
    sleep 15
    adb logcat -d -v time > "$log" || true
    if grep -q "\[RECOVERED\]" "$log"; then
      grep "\[RECOVERED\]" "$log" | head -20
      exit 1
    fi
    exit 0
  fi
  if ! adb shell pidof "$package" > /dev/null; then
    echo "The app is not running any more. Last lines of the log:"
    tail -80 "$log"
    exit 1
  fi
done

echo "The main menu did not appear within ${limit} seconds. Last lines of the log:"
tail -80 "$log"
exit 1
