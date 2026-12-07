# bolt-uhid

Shows the battery of keyboards and mice paired to a **Logitech Bolt** receiver
(`046d:c548`) the way any other wireless device's battery shows up: as a
`power_supply` the kernel exports, which UPower and desktops (KDE Plasma,
GNOME, …) pick up — **without a kernel module**.

```
$ upower -i /org/freedesktop/UPower/devices/battery_hid_acf87f94_battery_1
  model:                MX Keys S
  serial:               acf87f94
  percentage:           95%
  state:                discharging
```

## Why

The mainline kernel handles Unifying receivers with `hid-logitech-dj`, which
also exports device batteries. Bolt support there was reverted, so on a stock
kernel a Bolt receiver is a plain `hid-generic` device: the keyboard works,
but its battery is invisible. Patching the DJ driver back in (e.g. as a DKMS
module) brings the battery back, but also the problems it was removed for.

bolt-uhid keeps the stock driver and does the battery part in userspace.

## How it works

1. It talks HID++ over the receiver's HID++ interface (USB interface 2,
   `/dev/hidrawN`), the same way Solaar does: it finds each paired device's
   UnifiedBattery (`0x1004`) or BatteryStatus (`0x1000`) feature, its name
   and unit id, and reads the battery.
2. For each device it creates a virtual HID device through `/dev/uhid` whose
   report descriptor holds a *Battery Strength* and a *Charging* field.
   `hid-input` turns that into a `power_supply` named after the device's unit
   id (`hid-<unit id>-battery-1`), so it survives re-pairing.
3. It turns on the receiver's connection notifications (nobody else does
   without the DJ driver) and reacts to devices connecting, waking up,
   being unpaired and reporting battery changes. Everything is polled again
   every 5 minutes (`--interval`).

It is a single-threaded `poll(2)` loop; answers to the kernel's requests for
the virtual devices are served even while waiting for the receiver.

## Requirements

- Linux with `CONFIG_UHID` and `CONFIG_HID_BATTERY_STRENGTH`, 6.3 or newer
  for the charging flag (most distribution kernels qualify).
- The receiver bound by the stock driver (no patched `hid-logitech-dj`).
- Rust 1.91 or newer to build.

## Install

```sh
./install.sh
```

Run it as your normal user; it builds with `cargo` and uses `sudo` only to
install `/usr/local/bin/bolt-uhid`, the systemd unit `bolt-uhid@.service` and
the udev rule `70-bolt-uhid.rules`, which starts one instance per receiver
when it is plugged in and stops it when it is unplugged. Nothing needs to be
enabled.

```sh
./install.sh uninstall
```

removes all of it again.

## Usage

The service needs no attention. To see what it sees, without creating any
virtual devices:

```sh
bolt-uhid --dry-run -v
```

```
using /dev/hidraw4
found MX Keys S on device 1: Keyboard, UnifiedBattery at index 8, unit id acf87f94
MX Keys S (device 1): 95% discharging
```

A dry run may run next to the service. As a normal user it needs access to the
receiver's hidraw node (your session usually has it).

Options: `--interval <seconds>` between polls (default 300), `--hidraw
<node>` to serve a specific receiver, `-v` for diagnostics. To change the
service's interval, use a drop-in (`systemctl edit bolt-uhid@.service`).

## Limitations

- hid-input knows only *charging* and *discharging*: a full battery on the
  cable reads as discharging at 100 % (UPower shows it as fully charged).
- Devices that report only a coarse level get an approximate percentage
  (critical 5 %, low 20 %, good 50 %, full 100 %).
- UPower may list the device as a generic battery rather than a keyboard or
  mouse.

## Other tools

- `tools/wake-test.sh` suspends with an RTC alarm as a safety net and reports
  whether anything woke the machine early, and what. Useful for checking that
  a receiver does not wake the system from suspend.
- `test_uhid_battery.py` is the original Python proof of concept for the
  uhid battery.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
