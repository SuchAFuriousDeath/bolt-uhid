//! Classifying incoming reports and building requests, on top of the raw
//! layouts in [`super::raw`].
//!
//! hidraw hands us whole reports, report id first: 7 bytes for short (0x10)
//! and 20 bytes for long (0x11) reports. zerocopy checks length, report id,
//! device index and sub id against the layouts; anything that fits none of
//! them is not HID++ traffic we care about and is dropped by
//! [`Message::parse`].

use super::raw::{
    DeviceConnection, DeviceIndex, DeviceShortBody, DeviceShortReport, FunctionSw, Hidpp10ErrorCode, Hidpp20Error,
    Hidpp20ErrorCode, LINK_LOST, LongReport, LongReportId, Params, ReceiverIndex, ReceiverReport, Register,
    RegisterAccess, RegisterRequest, ShortReportId,
};
use std::fmt;
use zerocopy::TryFromBytes;

/// A report from the receiver, classified.
#[derive(Debug, Clone, Copy)]
pub enum Message {
    Long(LongReport),
    Hidpp20Error(Hidpp20Error),
    Receiver(ReceiverReport),
    Device(DeviceShortReport),
}

impl Message {
    /// `None` for reports of other kinds or with the wrong length.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        // Errors first: every HID++ 2.0 error is also a valid `LongReport`.
        Hidpp20Error::try_read_from_bytes(bytes)
            .map(Self::Hidpp20Error)
            .or_else(|_| LongReport::try_read_from_bytes(bytes).map(Self::Long))
            .or_else(|_| ReceiverReport::try_read_from_bytes(bytes).map(Self::Receiver))
            .or_else(|_| DeviceShortReport::try_read_from_bytes(bytes).map(Self::Device))
            .ok()
    }
}

/// Something the receiver or a device tells us without being asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A paired device (re)connected.
    LinkUp { dev: DeviceIndex, wireless_pid: u16 },
    /// A paired device went out of range or to sleep.
    LinkDown { dev: DeviceIndex },
    /// The device in this slot was unpaired.
    Unpaired { dev: DeviceIndex },
    /// An event from one of the device's features (function 0, software id 0).
    Feature { dev: DeviceIndex, feature_index: u8, params: Params },
}

impl Event {
    /// The event a message carries, `None` for answers to requests (late ones,
    /// or other programs' like Solaar's).
    pub fn from_message(message: Message) -> Option<Self> {
        match message {
            Message::Device(DeviceShortReport { device: dev, body: DeviceShortBody::Connection(c), .. }) => {
                Some(if c.link_up() {
                    Self::LinkUp { dev, wireless_pid: c.wireless_pid.get() }
                } else {
                    Self::LinkDown { dev }
                })
            }
            Message::Device(DeviceShortReport { device: dev, body: DeviceShortBody::Unpairing(_), .. }) => {
                Some(Self::Unpaired { dev })
            }
            Message::Long(r) if r.function_sw == FunctionSw::EVENT => {
                Some(Self::Feature { dev: r.device, feature_index: r.feature_index, params: r.params })
            }
            Message::Long(_)
            | Message::Hidpp20Error(_)
            | Message::Receiver(_)
            | Message::Device(DeviceShortReport { body: DeviceShortBody::Error(_), .. }) => None,
        }
    }
}

impl FunctionSw {
    /// What devices put into unsolicited events.
    pub const EVENT: Self = Self(0);

    pub const fn new(function: u8, software_id: u8) -> Self {
        Self((function << 4) | (software_id & 0x0f))
    }
}

impl LongReport {
    /// A HID++ 2.0 request to `device`.
    pub const fn new(device: DeviceIndex, feature_index: u8, function_sw: FunctionSw, params: Params) -> Self {
        Self { report_id: LongReportId::Long, device, feature_index, function_sw, params }
    }
}

impl RegisterRequest {
    /// A HID++ 1.0 access to one of the receiver's registers.
    pub const fn new(access: RegisterAccess, register: Register, value: [u8; 3]) -> Self {
        Self { report_id: ShortReportId::Short, device: ReceiverIndex::Receiver, access, register, value }
    }
}

impl DeviceConnection {
    pub const fn link_up(self) -> bool {
        self.flags & LINK_LOST == 0
    }
}

/// A HID++ 1.0 error code, by name if we know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidpp10Code(pub u8);

impl fmt::Display for Hidpp10Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code: Result<Hidpp10ErrorCode, _> = zerocopy::try_transmute!(self.0);

        match code {
            Ok(code) => write!(f, "HID++ 1.0 error {code:?}"),
            Err(_) => write!(f, "HID++ 1.0 error 0x{:02x}", self.0),
        }
    }
}

/// A HID++ 2.0 error code, by name if we know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidpp20Code(pub u8);

impl fmt::Display for Hidpp20Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code: Result<Hidpp20ErrorCode, _> = zerocopy::try_transmute!(self.0);

        match code {
            Ok(code) => write!(f, "HID++ 2.0 error {code:?}"),
            Err(_) => write!(f, "HID++ 2.0 error 0x{:02x}", self.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hidpp::raw::ReceiverBody;
    use zerocopy::IntoBytes;

    fn long(device: DeviceIndex, feature_index: u8, function_sw: u8, params: Params) -> LongReport {
        LongReport::new(device, feature_index, FunctionSw(function_sw), params)
    }

    #[test]
    fn link_up_and_down() {
        let up = Message::parse(&[0x10, 0x01, 0x41, 0x10, 0x01, 0x78, 0xb3]).and_then(Event::from_message);
        let down = Message::parse(&[0x10, 0x01, 0x41, 0x10, 0x41, 0x78, 0xb3]).and_then(Event::from_message);

        assert_eq!(up, Some(Event::LinkUp { dev: DeviceIndex::One, wireless_pid: 0xb378 }));
        assert_eq!(down, Some(Event::LinkDown { dev: DeviceIndex::One }));
    }

    #[test]
    fn unpairing() {
        let event = Message::parse(&[0x10, 0x03, 0x40, 0x00, 0x00, 0x00, 0x00]).and_then(Event::from_message);

        assert_eq!(event, Some(Event::Unpaired { dev: DeviceIndex::Three }));
    }

    #[test]
    fn hidpp10_error_about_a_device() {
        let message = Message::parse(&[0x10, 0x02, 0x8f, 0x08, 0x0b, 0x09, 0x00]);

        assert!(matches!(
            message,
            Some(Message::Device(DeviceShortReport { device: DeviceIndex::Two, body: DeviceShortBody::Error(e), .. }))
                if e.request_sub_id == 0x08 && e.request_address == 0x0b && e.code == 0x09
        ));
        assert_eq!(message.and_then(Event::from_message), None);
    }

    #[test]
    fn register_reply_from_the_receiver() {
        let message = Message::parse(&[0x10, 0xff, 0x81, 0x00, 0x00, 0x09, 0x00]);

        assert!(matches!(
            message,
            Some(Message::Receiver(ReceiverReport { body: ReceiverBody::GetRegister(r), .. }))
                if r.value == [0x00, 0x09, 0x00]
        ));
    }

    #[test]
    fn hidpp20_error_wins_over_long_report() {
        let mut params = Params::default();
        params[..2].copy_from_slice(&[0x1b, 0x05]);

        let message = Message::parse(long(DeviceIndex::One, 0xff, 0x08, params).as_bytes());

        assert!(matches!(
            message,
            Some(Message::Hidpp20Error(e))
                if e.feature_index == 0x08 && e.function_sw == FunctionSw(0x1b) && e.code == 0x05
        ));
    }

    #[test]
    fn feature_event_and_reply() {
        let event = Message::parse(long(DeviceIndex::One, 0x08, 0x00, [0x5f; 16]).as_bytes());
        let reply = Message::parse(long(DeviceIndex::One, 0x08, 0x1b, [0x5f; 16]).as_bytes());

        assert_eq!(
            event.and_then(Event::from_message),
            Some(Event::Feature { dev: DeviceIndex::One, feature_index: 0x08, params: [0x5f; 16] })
        );
        assert_eq!(reply.and_then(Event::from_message), None);
    }

    #[test]
    fn rejects_unknown_and_malformed() {
        // Unknown sub id, device index 0 and 7, receiver sub id on a device.
        assert!(Message::parse(&[0x10, 0x01, 0x42, 0, 0, 0, 0]).is_none());
        assert!(Message::parse(&[0x10, 0x00, 0x41, 0, 0, 0, 0]).is_none());
        assert!(Message::parse(&[0x10, 0x07, 0x41, 0, 0, 0, 0]).is_none());
        assert!(Message::parse(&[0x10, 0x01, 0x80, 0, 0, 0, 0]).is_none());
        // Short report id with long length and vice versa.
        assert!(Message::parse(&[0x10, 0x01, 0x41, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
        assert!(Message::parse(&[0x11, 0x01, 0x08, 0, 0, 0, 0]).is_none());
        // Truncated, empty, other report ids.
        assert!(Message::parse(&[0x10, 0x01, 0x41]).is_none());
        assert!(Message::parse(&[]).is_none());
        assert!(Message::parse(&[0x12; 64]).is_none());
    }

    #[test]
    fn error_codes_by_name() {
        assert_eq!(Hidpp10Code(0x09).to_string(), "HID++ 1.0 error ResourceError");
        assert_eq!(Hidpp20Code(0x09).to_string(), "HID++ 2.0 error Unsupported");
        assert_eq!(Hidpp20Code(0x42).to_string(), "HID++ 2.0 error 0x42");
    }

    #[test]
    fn function_sw_packing() {
        assert_eq!(FunctionSw::new(1, 0x0b), FunctionSw(0x1b));
        assert_eq!(FunctionSw::new(2, 0x1f), FunctionSw(0x2f));
    }
}
