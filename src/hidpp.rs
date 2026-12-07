//! HID++ over a Logitech Bolt receiver's hidraw node (USB interface 2):
//! HID++ 1.0 to the receiver, HID++ 2.0 to the paired devices.
//!
//! Reads device names, kinds, unit ids and battery status. The only thing
//! written is the receiver's notification register; nothing is written to
//! the devices' configuration.

mod battery;
mod calls;
mod features;
mod message;
mod node;
mod raw;
mod transport;

pub use battery::{BatteryFeature, ChargeState, Reading};
pub use features::{DeviceKindError, DeviceNameError, FindBatteryError, ReadBatteryError, UnitId, UnitIdError};
pub use message::Event;
pub use node::{FindHidrawError, find_bolt_hidraw, is_bolt_hidraw};
pub use raw::{DeviceIndex, DeviceKind};
pub use transport::{Bolt, LockError, OpenError, ReadError, Role, Session};

use std::fmt;

impl fmt::Display for DeviceIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", *self as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerocopy::{IntoBytes, TryFromBytes};

    #[test]
    fn device_index_round_trip() {
        let all = [
            DeviceIndex::One,
            DeviceIndex::Two,
            DeviceIndex::Three,
            DeviceIndex::Four,
            DeviceIndex::Five,
            DeviceIndex::Six,
        ];

        all.into_iter().zip(1u8..).for_each(|(dev, number)| {
            assert_eq!(dev.as_bytes(), [number]);
            assert_eq!(DeviceIndex::try_read_from_bytes(&[number]).ok(), Some(dev));
            assert_eq!(dev.to_string(), number.to_string());
        });

        assert!(DeviceIndex::try_read_from_bytes(&[0]).is_err());
        assert!(DeviceIndex::try_read_from_bytes(&[7]).is_err());
        assert!(DeviceIndex::try_read_from_bytes(&[0xff]).is_err());
    }
}
