# Sourced by the vm.sh of each test machine, which sets `utmctl` and `name`.

# macOS puts an idle UTM in the background. A machine that starts at that moment inherits the lowest priority and keeps it
# until it is off: it gets only the slow cores, and nothing lifts it. A UTM that has just opened is never in that state.
start_awake() {
  local others; others=$("$utmctl" list | tail -n +2 | grep -v ' stopped ' || true)
  if [ -z "$others" ]; then
    osascript -e 'tell application "UTM" to quit' >/dev/null
    for _ in $(seq 1 40); do pgrep -xq 'UTM|QEMUHelper' || break; sleep 0.25; done
  fi
  # UTM starts the machine and still answers -10004 to `--hide` when it has no window to hide.
  "$utmctl" start "$name" --hide 2> >(grep -v 'OSStatus error -10004' >&2)
  sleep 3
  local priority; priority=$(ps -o pri= -p "$(pgrep -nx QEMULauncher)" 2>/dev/null | tr -d ' ' || true)
  [ "${priority:-31}" -gt 4 ] || echo "vm.sh: macOS runs \"$name\" at its lowest priority, so it will be about three times slower. Turn off every machine of UTM and start it again." >&2
}
