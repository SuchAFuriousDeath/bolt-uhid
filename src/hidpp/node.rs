//! Finding the receiver's HID++ hidraw node.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

const HIDRAW_CLASS: &str = "/sys/class/hidraw";
const BOLT_HID_ID: &str = "HID_ID=0003:0000046D:0000C548";
/// The HID++ interface is USB interface 2.
const HIDPP_PHYS_SUFFIX: &str = "/input2";

#[derive(Debug, Error)]
pub enum FindHidrawError {
    #[error("cannot list {HIDRAW_CLASS}")]
    ListHidraw(#[source] io::Error),
    #[error("no Logitech Bolt receiver (046d:c548) found")]
    NotFound,
}

/// The first Bolt receiver's HID++ hidraw node, in numeric order.
pub fn find_bolt_hidraw() -> Result<PathBuf, FindHidrawError> {
    let mut names = fs::read_dir(HIDRAW_CLASS)
        .map_err(FindHidrawError::ListHidraw)?
        .flatten()
        .map(|entry| entry.file_name())
        .collect::<Vec<_>>();

    names.sort_by_key(|name| node_number(name));

    names
        .into_iter()
        .find(|name| is_bolt_hidpp_node(name))
        .map(|name| Path::new("/dev").join(name))
        .ok_or(FindHidrawError::NotFound)
}

/// Whether `path` (`/dev/hidrawN`) is a Bolt receiver's HID++ interface.
pub fn is_bolt_hidraw(path: &Path) -> bool {
    path.file_name().is_some_and(is_bolt_hidpp_node)
}

/// `N` of `hidrawN`, so `hidraw10` sorts after `hidraw9`.
fn node_number(name: &OsStr) -> Option<u32> {
    name.to_str()?.strip_prefix("hidraw")?.parse().ok()
}

fn is_bolt_hidpp_node(name: &OsStr) -> bool {
    // A node that vanished or cannot be read is simply not ours.
    fs::read_to_string(Path::new(HIDRAW_CLASS).join(name).join("device/uevent"))
        .is_ok_and(|uevent| uevent_is_bolt_hidpp(&uevent))
}

/// Whether a HID device's uevent describes a Bolt receiver's HID++ interface.
fn uevent_is_bolt_hidpp(uevent: &str) -> bool {
    let is_bolt = uevent.lines().any(|line| line == BOLT_HID_ID);
    let is_hidpp = uevent.lines().any(|line| line.starts_with("HID_PHYS=") && line.ends_with(HIDPP_PHYS_SUFFIX));

    is_bolt && is_hidpp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_the_hidpp_interface() {
        let hidpp = "DRIVER=hid-generic\nHID_ID=0003:0000046D:0000C548\nHID_PHYS=usb-0000:0d:00.0-5.2.1/input2\n";
        let keyboard = "HID_ID=0003:0000046D:0000C548\nHID_PHYS=usb-0000:0d:00.0-5.2.1/input0\n";
        let other = "HID_ID=0003:0000046D:0000C52B\nHID_PHYS=usb-0000:0d:00.0-1/input2\n";

        assert!(uevent_is_bolt_hidpp(hidpp));
        assert!(!uevent_is_bolt_hidpp(keyboard));
        assert!(!uevent_is_bolt_hidpp(other));
        assert!(!uevent_is_bolt_hidpp(""));
    }

    #[test]
    fn numeric_node_order() {
        assert!(node_number(OsStr::new("hidraw9")) < node_number(OsStr::new("hidraw10")));
        assert_eq!(node_number(OsStr::new("other")), None);
    }
}
