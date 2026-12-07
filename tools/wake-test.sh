#!/bin/sh
# Suspend to RAM with an RTC alarm as a safety net and report whether
# something woke the machine earlier, and what (by sysfs wakeup_count).
#
#   tools/wake-test.sh [none|bolt-uhid|solaar-rs|both] [seconds]
#
# The first argument says which programs may keep the Bolt receiver's
# hidraw nodes open during the test; the others are stopped first and
# restored afterwards. Default: none, 20 seconds. Don't touch keyboard or
# mouse until it is back.

set -eu

KEEP=${1:-none}
SECONDS_ASLEEP=${2:-20}

case "$KEEP" in
    none | bolt-uhid | solaar-rs | both) ;;
    *)
        echo "usage: $0 [none|bolt-uhid|solaar-rs|both] [seconds]" >&2
        exit 2
        ;;
esac

if [ "$(id -u)" -eq 0 ]; then
    echo "run this as your normal user; it uses sudo where needed" >&2
    exit 1
fi

# "<count> <device>" for every device that can wake the system; devices
# without wakeup have an empty count and are left out.
wakeup_counts() {
    find /sys/devices -path '*/power/wakeup_count' 2>/dev/null | while read -r f; do
        count=$(cat "$f" 2>/dev/null || true)

        if [ -n "$count" ]; then
            printf '%s %s\n' "$count" "${f%/power/wakeup_count}"
        fi
    done | sort -k2
}

describe() {
    product=$(cat "$1/product" 2>/dev/null || true)
    name=$(cat "$1/name" 2>/dev/null || true)
    echo "$1 ${product:-$name}"
}

stopped_uhid=""
stopped_solaar=no

# Masked, not just stopped: the udev rule re-applies SYSTEMD_WANTS on every
# "change" event, and one comes right when the suspend starts.
if [ "$KEEP" = none ] || [ "$KEEP" = solaar-rs ]; then
    stopped_uhid=$(systemctl list-units --plain --no-legend --state=active 'bolt-uhid@*' | awk '{print $1}')

    for unit in $stopped_uhid; do
        sudo systemctl mask --runtime --quiet "$unit"
        sudo systemctl stop "$unit"
    done
fi

if [ "$KEEP" = none ] || [ "$KEEP" = bolt-uhid ]; then
    if pkill -x solaar-rs; then
        stopped_solaar=yes
    fi
fi

sleep 1
echo "hidraw openers now:"
sudo fuser -v /dev/hidraw* 2>&1 | grep -v '^\s*USER' || echo "  (none)"

before=$(mktemp)
after=$(mktemp)
wakeup_counts > "$before"

sudo -v
echo "suspending for up to ${SECONDS_ASLEEP}s; hands off..."
start=$(date +%s)
sudo rtcwake -m mem -s "$SECONDS_ASLEEP" >/dev/null
end=$(date +%s)

wakeup_counts > "$after"
slept=$((end - start))

echo
echo "slept ${slept}s of ${SECONDS_ASLEEP}s"

if [ "$slept" -lt $((SECONDS_ASLEEP - 2)) ]; then
    echo "=> woke up EARLY"
else
    echo "=> woke up by the alarm"
fi

echo
echo "devices whose wakeup_count went up:"
join -j 2 -o 1.1,2.1,0 "$before" "$after" | while read -r old new dev; do
    if [ "$old" != "$new" ]; then
        echo "  $old -> $new  $(describe "$dev")"
    fi
done
echo "last wakeup IRQ: $(cat /sys/power/pm_wakeup_irq 2>/dev/null || echo unknown)"

rm -f "$before" "$after"

for unit in $stopped_uhid; do
    sudo systemctl unmask --runtime --quiet "$unit"
    sudo systemctl start "$unit"
done

if [ "$stopped_solaar" = yes ]; then
    setsid solaar-rs >/dev/null 2>&1 &
fi

echo "restored: bolt-uhid=[${stopped_uhid}] solaar-rs=$stopped_solaar"
