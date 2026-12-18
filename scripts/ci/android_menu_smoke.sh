#!/usr/bin/env bash
# Installs the debug APK on the running emulator, starts the game and waits for its main
# menu. Fails when a system is skipped or fails (the game logs those as [RECOVERED] and
# carries on, which is how a blank menu once went unnoticed), when the app dies, or when
# the menu does not appear in time, or when the emulator itself stops.
#
# Usage: android_menu_smoke.sh <apk> [seconds]
set -euo pipefail

apk="$1"
limit="${2:-300}"
package="com.trilltino.xfchess"
log="$(mktemp)"

# adb waits forever for a device that has gone, so every call has a time limit.
a() { timeout 60 adb "$@"; }

a install -r "$apk"
a logcat -c
a shell am start -n "$package/.MainActivity"

deadline=$((SECONDS + limit))
while (( SECONDS < deadline )); do
  sleep 5
  if [[ "$(timeout 15 adb get-state 2>/dev/null)" != "device" ]]; then
    echo "The emulator stopped. Last lines of the log:"
    tail -80 "$log"
    exit 1
  fi
  a logcat -d -v time > "$log" || true
  if grep -q "\[RECOVERED\]" "$log"; then
    echo "A system failed or was skipped:"
    grep "\[RECOVERED\]" "$log" | head -20
    exit 1
  fi
  if grep -q "\[MAIN_MENU\] menu shown" "$log"; then
    echo "The main menu appeared."
    # Run a little longer: a skipped menu system shows up in the frames after this.
    sleep 15
    a logcat -d -v time > "$log" || true
    if grep -q "\[RECOVERED\]" "$log"; then
      grep "\[RECOVERED\]" "$log" | head -20
      exit 1
    fi
    exit 0
  fi
  if ! a shell pidof "$package" > /dev/null; then
    echo "The app is not running any more. Last lines of the log:"
    tail -80 "$log"
    exit 1
  fi
done

echo "The main menu did not appear within ${limit} seconds. Last lines of the log:"
tail -80 "$log"
exit 1
