#!/usr/bin/env bash
# Installs the debug APK on the running emulator, starts the game and waits for its main
# menu. Fails when a system is skipped or fails (the game logs those as [RECOVERED] and
# carries on, which is how a blank menu once went unnoticed), when the app dies, or when
# the menu does not appear in time, when Android destroys the game's activity (the game
# cannot recover from that and would hang), when the game cannot reach the XFChess server
# (Android checks certificates its own way, and once refused ours on every phone), or when
# the emulator itself stops.
#
# Usage: android_menu_smoke.sh <apk> [seconds]
set -euo pipefail

apk="$1"
limit="${2:-300}"
package="com.trilltino.xfchess"
log="$(mktemp)"

# adb waits forever for a device that has gone, so every call has a time limit.
a() { timeout 60 adb "$@"; }

# The rest of Android is busy after a boot, so show only what concerns the game.
about_the_game() {
  grep -E "$package|configuration_changed|lowmemorykiller|AndroidRuntime|F/libc|F/DEBUG|xfchess" "$log" \
    | grep -v "after GameActivity was destroyed" | tail -100
}

# The game asks the server for its client policy as it starts, and tries four times: this
# emulator can need longer than one request's time limit to load the certificate store.
check_server_contact() {
  local wait_until=$((SECONDS + 120))
  while (( SECONDS < wait_until )); do
    if grep -q "\[UPDATE\] Reached the server" "$log"; then
      echo "The game reached the server."
      return 0
    fi
    grep -q "\[UPDATE\] Client policy check failed" "$log" && break
    sleep 5
  done
  # An outage is not a fault in the app.
  if ! curl -fsS -m 20 -o /dev/null https://xfchess.com/api/client/policy; then
    echo "The server does not answer this machine either, so the contact check is skipped."
    return 0
  fi
  echo "The server is up, but the game could not reach it:"
  grep -E "\[UPDATE\]|platform_verifier|platformverifier|CertPathValidator" "$log" | tail -20 || true
  exit 1
}

a install -r "$apk"
a logcat -c
# Followed from the start: once the activity is gone the game logs so much that Android
# drops the lines that say why. The events buffer names the change that caused it.
adb logcat -b main,system,crash,events -v time > "$log" 2>/dev/null &
follower=$!
trap 'kill "$follower" 2>/dev/null || true' EXIT
a shell am start -n "$package/.MainActivity"

deadline=$((SECONDS + limit))
missing=0
while (( SECONDS < deadline )); do
  sleep 5
  if [[ "$(timeout 15 adb get-state 2>/dev/null)" != "device" ]]; then
    echo "The emulator stopped. Last lines of the log:"
    tail -80 "$log"
    exit 1
  fi
  if grep -q "after GameActivity was destroyed" "$log"; then
    echo "Android destroyed the game's activity while it was starting:"
    about_the_game
    exit 1
  fi
  if grep -q "\[RECOVERED\]" "$log"; then
    echo "A system failed or was skipped:"
    grep "\[RECOVERED\]" "$log" | head -20
    exit 1
  fi
  if grep -q "\[MAIN_MENU\] menu shown" "$log"; then
    echo "The main menu appeared."
    # Run a little longer: a skipped menu system shows up in the frames after this.
    sleep 15
    if grep -q "\[RECOVERED\]" "$log"; then
      grep "\[RECOVERED\]" "$log" | head -20
      exit 1
    fi
    check_server_contact
    exit 0
  fi
  # One failed lookup is not proof: a busy emulator sometimes does not answer.
  if a shell pidof "$package" > /dev/null; then
    missing=0
  elif (( ++missing >= 3 )); then
    echo "The app is not running any more. What the log says about it:"
    about_the_game
    exit 1
  fi
done

echo "The main menu did not appear within ${limit} seconds. What the log says about the app:"
about_the_game
exit 1
