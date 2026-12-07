#!/usr/bin/env python3
"""Proof of concept: create a virtual HID device via /dev/uhid whose report
descriptor contains a Battery Strength usage, feed it a capacity, and check
whether the kernel exposes a power_supply and UPower picks it up.

Run with sudo (needs /dev/uhid). Cleans up the device on exit.
"""
import os, struct, subprocess, sys, time, glob

UHID_DESTROY, UHID_CREATE2, UHID_INPUT2 = 1, 11, 12
EVENT_SIZE = 4 + 4372          # __u32 type + largest union member (create2)
BUS_VIRTUAL = 0x06

# Generic Desktop / Keyboard application collection holding one
# Generic Device Controls / Battery Strength input field (0..100 %).
RDESC = bytes([
    0x05, 0x01,       # Usage Page (Generic Desktop)
    0x09, 0x06,       # Usage (Keyboard)
    0xA1, 0x01,       # Collection (Application)
    0x85, 0x01,       #   Report ID (1)
    # One byte of modifier keys, always sent as 0: gives hid-input a real
    # input element so it claims the device and processes the battery field.
    0x05, 0x07,       #   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       #   Usage Minimum (Left Control)
    0x29, 0xE7,       #   Usage Maximum (Right GUI)
    0x15, 0x00,       #   Logical Minimum (0)
    0x25, 0x01,       #   Logical Maximum (1)
    0x75, 0x01,       #   Report Size (1)
    0x95, 0x08,       #   Report Count (8)
    0x81, 0x02,       #   Input (Data,Var,Abs)
    0x05, 0x06,       #   Usage Page (Generic Device Controls)
    0x09, 0x20,       #   Usage (Battery Strength)
    0x15, 0x00,       #   Logical Minimum (0)
    0x25, 0x64,       #   Logical Maximum (100)
    0x75, 0x08,       #   Report Size (8)
    0x95, 0x01,       #   Report Count (1)
    0x81, 0x02,       #   Input (Data,Var,Abs)
    0xC0,             # End Collection
])


def ev(kind, payload=b""):
    data = struct.pack("<I", kind) + payload
    return data + bytes(EVENT_SIZE - len(data))


def create(fd, name):
    payload = (name.encode().ljust(128, b"\0") + b"uhid-test".ljust(64, b"\0")
               + b"bolt-uhid-test".ljust(64, b"\0")
               + struct.pack("<HHIIII", len(RDESC), BUS_VIRTUAL, 0x046D, 0xB378, 1, 0)
               + RDESC)
    os.write(fd, ev(UHID_CREATE2, payload))


def send_capacity(fd, pct):
    report = bytes([0x01, 0x00, pct])   # report id, modifiers=0, battery
    os.write(fd, ev(UHID_INPUT2, struct.pack("<H", len(report)) + report))


def main():
    fd = os.open("/dev/uhid", os.O_RDWR | os.O_CLOEXEC)
    try:
        create(fd, "MX Keys S (uhid battery test)")
        time.sleep(1.0)
        for pct in (42, 42, 42):
            send_capacity(fd, pct)
            time.sleep(0.5)
        time.sleep(1.5)

        supplies = [p for p in glob.glob("/sys/class/power_supply/hid-*")
                    if "bolt-uhid-test" in p or "uhid" in open(p + "/device/uevent", errors="ignore").read()]
        if not supplies:
            supplies = glob.glob("/sys/class/power_supply/hid-*battery*")
        print("power_supply nodes:", supplies or "NONE")
        for p in supplies:
            print("---", p)
            print(open(p + "/uevent").read())
        print("--- upower -e")
        print(subprocess.run(["upower", "-e"], capture_output=True, text=True).stdout)
        for line in subprocess.run(["upower", "-e"], capture_output=True, text=True).stdout.split():
            if "hid_" in line and "battery" in line:
                print(subprocess.run(["upower", "-i", line], capture_output=True, text=True).stdout)
        print(">> keeping the device for 20 s so you can look at Plasma's battery popup...")
        for _ in range(40):
            send_capacity(fd, 42)
            time.sleep(0.5)
    finally:
        os.write(fd, ev(UHID_DESTROY))
        os.close(fd)
        print(">> virtual device destroyed")


if __name__ == "__main__":
    if os.geteuid() != 0:
        sys.exit("run with sudo")
    main()
