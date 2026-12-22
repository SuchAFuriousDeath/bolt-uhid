//! Virtual HID device via /dev/uhid that only carries a battery.
//!
//! hid-input turns the Battery Strength field into a power_supply. It only
//! processes reports once it has claimed the device, which requires a real
//! input element, hence the (never pressed) modifier keys. For a keyboard the
//! descriptor also has an ordinary key array: only then does udev mark the
//! input device `ID_INPUT_KEYBOARD`, and UPower lists the battery as a
//! keyboard's (KDE then shows a keyboard icon and says "Keyboard Battery
//! Low") rather than a generic one. For a mouse or trackball it is a mouse
//! instead, with buttons and a relative X/Y that never move: udev marks that
//! `ID_INPUT_MOUSE`, and UPower lists the battery as a mouse's.
//!
//! The device is added asynchronously after `UHID_CREATE2`, so the first input
//! report usually arrives before any driver and is dropped. Until hid-input
//! has seen a report it asks for one with `UHID_GET_REPORT` on every sysfs
//! read. The main loop polls each device's fd and calls
//! [`UhidBattery::handle_kernel_event`], which answers those from the last
//! report and then sends it as input too: a query proves the driver is
//! listening. It also resends the report on `UHID_OPEN`.
//!
//! Closing the fd (dropping [`UhidBattery`]) destroys the device.

mod raw;

use crate::percent::Percent;
use raw::{
    BatteryReport, Bus, Create2Event, Create2Kind, GetReportErrorEvent, GetReportReplyEvent, GetReportReplyKind,
    Input2Event, Input2Kind, KernelEvent, ReportType, SetReportReplyEvent, SetReportReplyKind,
};
use rustix::io::Errno;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use thiserror::Error;
use zerocopy::{Immutable, IntoBytes, TryFromBytes};

const UHID_PATH: &str = "/dev/uhid";

const REPORT_ID: u8 = 1;
/// The device's version (like USB's bcdDevice); a virtual battery has none
/// worth reporting.
const VERSION: u32 = 1;
/// HID country code: 0 is "not localized", right for keys nobody presses.
const COUNTRY: u32 = 0;
const PHYS: &str = "bolt-uhid";
/// errno for "no report to give" / "not supported" in report replies.
const EIO: u16 = Errno::IO.raw_os_error() as u16;

/// Length of [`KEYBOARD_RDESC`]; the array type makes the compiler check it.
const KEYBOARD_RDESC_LEN: usize = 67;

/// Length of [`MOUSE_RDESC`]; the array type makes the compiler check it.
const MOUSE_RDESC_LEN: usize = 82;

/// Length of [`OTHER_RDESC`]; the array type makes the compiler check it.
const OTHER_RDESC_LEN: usize = 61;

/// A keyboard: modifiers and a key array, never pressed, then the battery.
#[rustfmt::skip]
const KEYBOARD_RDESC: [u8; KEYBOARD_RDESC_LEN] = [
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x85, REPORT_ID,  //   Report ID
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       //   Usage Minimum (Left Control)
    0x29, 0xE7,       //   Usage Maximum (Right GUI)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data,Var,Abs)        modifiers, always 0
    0x19, 0x00,       //   Usage Minimum (0)
    0x29, 0x65,       //   Usage Maximum (Keyboard Application)
    0x25, 0x65,       //   Logical Maximum (101)
    0x75, 0x08,       //   Report Size (8)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x00,       //   Input (Data,Array,Abs)      key, always 0 (none)
    0x05, 0x06,       //   Usage Page (Generic Device Controls)
    0x09, 0x20,       //   Usage (Battery Strength)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x64,       //   Logical Maximum (100)
    0x75, 0x08,       //   Report Size (8)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x02,       //   Input (Data,Var,Abs)        battery %
    0x05, 0x85,       //   Usage Page (Battery System)
    0x09, 0x44,       //   Usage (Charging)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x02,       //   Input (Data,Var,Abs)        charging flag
    0x95, 0x07,       //   Report Count (7)
    0x81, 0x03,       //   Input (Const)               padding
    0xC0,             // End Collection
];

/// A mouse: three buttons and a 4-bit relative X/Y, never pressed or moved,
/// then the battery. Same report layout as [`KEYBOARD_RDESC`]: the buttons
/// take the modifier byte, X and Y the key byte.
#[rustfmt::skip]
const MOUSE_RDESC: [u8; MOUSE_RDESC_LEN] = [
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x02,       // Usage (Mouse)
    0xA1, 0x01,       // Collection (Application)
    0x85, REPORT_ID,  //   Report ID
    0x09, 0x01,       //   Usage (Pointer)
    0xA1, 0x00,       //   Collection (Physical)
    0x05, 0x09,       //     Usage Page (Button)
    0x19, 0x01,       //     Usage Minimum (1)
    0x29, 0x03,       //     Usage Maximum (3)
    0x15, 0x00,       //     Logical Minimum (0)
    0x25, 0x01,       //     Logical Maximum (1)
    0x75, 0x01,       //     Report Size (1)
    0x95, 0x03,       //     Report Count (3)
    0x81, 0x02,       //     Input (Data,Var,Abs)      buttons, always 0
    0x75, 0x05,       //     Report Size (5)
    0x95, 0x01,       //     Report Count (1)
    0x81, 0x03,       //     Input (Const)             padding
    0x05, 0x01,       //     Usage Page (Generic Desktop)
    0x09, 0x30,       //     Usage (X)
    0x09, 0x31,       //     Usage (Y)
    0x15, 0xF8,       //     Logical Minimum (-8)
    0x25, 0x07,       //     Logical Maximum (7)
    0x75, 0x04,       //     Report Size (4)
    0x95, 0x02,       //     Report Count (2)
    0x81, 0x06,       //     Input (Data,Var,Rel)      X and Y, always 0
    0xC0,             //   End Collection
    0x05, 0x06,       //   Usage Page (Generic Device Controls)
    0x09, 0x20,       //   Usage (Battery Strength)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x64,       //   Logical Maximum (100)
    0x75, 0x08,       //   Report Size (8)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x02,       //   Input (Data,Var,Abs)        battery %
    0x05, 0x85,       //   Usage Page (Battery System)
    0x09, 0x44,       //   Usage (Charging)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x02,       //   Input (Data,Var,Abs)        charging flag
    0x95, 0x07,       //   Report Count (7)
    0x81, 0x03,       //   Input (Const)               padding
    0xC0,             // End Collection
];

/// Anything else: the modifiers only (so hid-input claims the device), a
/// padding byte where a keyboard has its keys, then the battery. Same report
/// layout as [`KEYBOARD_RDESC`].
#[rustfmt::skip]
const OTHER_RDESC: [u8; OTHER_RDESC_LEN] = [
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x85, REPORT_ID,  //   Report ID
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       //   Usage Minimum (Left Control)
    0x29, 0xE7,       //   Usage Maximum (Right GUI)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data,Var,Abs)        modifiers, always 0
    0x75, 0x08,       //   Report Size (8)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x03,       //   Input (Const)               padding
    0x05, 0x06,       //   Usage Page (Generic Device Controls)
    0x09, 0x20,       //   Usage (Battery Strength)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x64,       //   Logical Maximum (100)
    0x75, 0x08,       //   Report Size (8)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x02,       //   Input (Data,Var,Abs)        battery %
    0x05, 0x85,       //   Usage Page (Battery System)
    0x09, 0x44,       //   Usage (Charging)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x01,       //   Report Count (1)
    0x81, 0x02,       //   Input (Data,Var,Abs)        charging flag
    0x95, 0x07,       //   Report Count (7)
    0x81, 0x03,       //   Input (Const)               padding
    0xC0,             // End Collection
];

/// Length of a [`BatteryReport`], as uhid wants it.
const REPORT_LEN: u16 = 5;
const _: () = assert!(size_of::<BatteryReport>() == REPORT_LEN as usize);

/// What the virtual device presents itself as, which decides how UPower
/// lists its battery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Keyboard,
    Mouse,
    Other,
}

#[derive(Debug, Error)]
pub enum CreateError {
    #[error("cannot open {UHID_PATH}")]
    Open(#[source] io::Error),
    #[error("cannot create the virtual device")]
    Create(#[source] io::Error),
}

#[derive(Debug, Error)]
pub enum ReportError {
    #[error("cannot send a battery report of {percent}")]
    Write {
        percent: Percent,
        #[source]
        source: io::Error,
    },
}

impl ReportError {
    /// The kernel gave up on the device (e.g. adding it failed); it only
    /// refuses input with EINVAL from then on and must be recreated.
    pub fn device_is_gone(&self) -> bool {
        let Self::Write { source, .. } = self;

        Errno::from_io_error(source) == Some(Errno::INVAL)
    }
}

#[derive(Debug, Error)]
pub enum HandleKernelEventError {
    #[error("cannot read a request from the kernel")]
    Read(#[source] io::Error),
    #[error("cannot answer the kernel's request {id}")]
    Reply {
        id: u32,
        #[source]
        source: io::Error,
    },
    #[error("cannot send the last battery report")]
    Input(#[source] io::Error),
}

pub struct UhidBattery {
    file: File,
    /// What the kernel gets when it asks for a report.
    last: Option<BatteryReport>,
}

/// The kernel's limit for report descriptors (`HID_MAX_DESCRIPTOR_SIZE`).
const MAX_RDESC_LEN: usize = 4096;

impl<const N: usize> Create2Event<N> {
    /// The event creating a device with report descriptor `rdesc`.
    fn new(name: &str, uniq: &str, vendor: u32, product: u32, rdesc: [u8; N]) -> Self {
        // Checked at compile time, so the cast cannot truncate.
        let rd_size = const {
            assert!(N <= MAX_RDESC_LEN, "report descriptor too long for uhid");
            N as u16
        };

        Self {
            kind: Create2Kind::Create2,
            name: fixed(name),
            phys: fixed(PHYS),
            uniq: fixed(uniq),
            rd_size: rd_size.into(),
            bus: Bus::Virtual,
            vendor: vendor.into(),
            product: product.into(),
            version: VERSION.into(),
            country: COUNTRY.into(),
            rd_data: rdesc,
        }
    }
}

impl BatteryReport {
    fn new(percent: Percent, charging: bool) -> Self {
        Self { report_id: REPORT_ID, modifiers: 0, key: 0, percent, charging: u8::from(charging) }
    }
}

impl Input2Event {
    fn new(report: BatteryReport) -> Self {
        Self { kind: Input2Kind::Input2, size: REPORT_LEN.into(), data: report }
    }
}

impl GetReportReplyEvent {
    /// Answers request `id` with `report`.
    fn new(id: u32, report: BatteryReport) -> Self {
        Self {
            kind: GetReportReplyKind::GetReportReply,
            id: id.into(),
            err: 0.into(),
            size: REPORT_LEN.into(),
            data: report,
        }
    }
}

impl GetReportErrorEvent {
    /// Refuses request `id` with EIO.
    fn new(id: u32) -> Self {
        Self { kind: GetReportReplyKind::GetReportReply, id: id.into(), err: EIO.into(), size: 0.into() }
    }
}

impl SetReportReplyEvent {
    /// Refuses request `id` with EIO: our descriptors have no output or
    /// feature reports to set.
    fn new(id: u32) -> Self {
        Self { kind: SetReportReplyKind::SetReportReply, id: id.into(), err: EIO.into() }
    }
}

/// A NUL-terminated string in a fixed `N`-byte field, truncated at a
/// character boundary if needed.
fn fixed<const N: usize>(s: &str) -> [u8; N] {
    const { assert!(N > 0, "no room for the NUL") };

    let mut out = [0; N];
    let end = s.floor_char_boundary(N - 1);

    out.iter_mut().zip(s.bytes().take(end)).for_each(|(o, b)| *o = b);

    out
}

impl UhidBattery {
    /// `uniq` must be unique per device; it becomes part of the
    /// power_supply name (hid-<uniq>-battery-1).
    pub fn create(name: &str, uniq: &str, vendor: u32, product: u32, shape: Shape) -> Result<Self, CreateError> {
        let file = OpenOptions::new().read(true).write(true).open(UHID_PATH).map_err(CreateError::Open)?;

        let mut uhid = Self { file, last: None };

        match shape {
            Shape::Keyboard => uhid.send(&Create2Event::new(name, uniq, vendor, product, KEYBOARD_RDESC)),
            Shape::Mouse => uhid.send(&Create2Event::new(name, uniq, vendor, product, MOUSE_RDESC)),
            Shape::Other => uhid.send(&Create2Event::new(name, uniq, vendor, product, OTHER_RDESC)),
        }
        .map_err(CreateError::Create)?;

        Ok(uhid)
    }

    pub fn report(&mut self, percent: Percent, charging: bool) -> Result<(), ReportError> {
        let report = BatteryReport::new(percent, charging);

        self.last = Some(report);

        self.send_input(report).map_err(|source| ReportError::Write { percent, source })
    }

    /// Act on one event from the kernel; call when the fd is readable.
    pub fn handle_kernel_event(&mut self) -> Result<(), HandleKernelEventError> {
        // Only the start of each event matters: a read takes the whole event
        // off the queue, however much of it fits.
        let mut buf = [0u8; size_of::<KernelEvent>()];

        self.file.read_exact(&mut buf).map_err(HandleKernelEventError::Read)?;

        // Kinds we do not care about do not parse.
        let Ok(event) = KernelEvent::try_read_from_bytes(&buf) else {
            return Ok(());
        };

        match event {
            KernelEvent::Open => self.resend(),
            KernelEvent::GetReport(r) => self.reply_get_report(r.id.get(), r.rnum, r.rtype),
            KernelEvent::SetReport(r) => self.reply_set_report(r.id.get()),
            KernelEvent::Start(_) | KernelEvent::Stop | KernelEvent::Close => Ok(()),
        }
    }

    /// Send the last report as input again, if there is one.
    fn resend(&mut self) -> Result<(), HandleKernelEventError> {
        self.last.map_or(Ok(()), |report| self.send_input(report)).map_err(HandleKernelEventError::Input)
    }

    /// Answer with the last report, then send it as input too, now that
    /// hid-input certainly listens. Refuse with EIO if there is none yet or
    /// the kernel asks for a report we do not have.
    fn reply_get_report(&mut self, id: u32, rnum: u8, rtype: ReportType) -> Result<(), HandleKernelEventError> {
        let Some(report) = self.last.filter(|_| rnum == REPORT_ID && rtype == ReportType::Input) else {
            return self
                .send(&GetReportErrorEvent::new(id))
                .map_err(|source| HandleKernelEventError::Reply { id, source });
        };

        self.send(&GetReportReplyEvent::new(id, report))
            .map_err(|source| HandleKernelEventError::Reply { id, source })?;

        self.resend()
    }

    /// Our descriptors have no output or feature reports: refuse.
    fn reply_set_report(&mut self, id: u32) -> Result<(), HandleKernelEventError> {
        self.send(&SetReportReplyEvent::new(id)).map_err(|source| HandleKernelEventError::Reply { id, source })
    }

    fn send_input(&mut self, report: BatteryReport) -> io::Result<()> {
        self.send(&Input2Event::new(report))
    }

    /// Write one whole event; uhid takes exactly one event per write().
    fn send<E: IntoBytes + Immutable>(&mut self, event: &E) -> io::Result<()> {
        self.file.write_all(event.as_bytes())
    }
}

impl AsFd for UhidBattery {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    /// Offsets and sizes of `struct uhid_event` and its members (packed).
    #[test]
    fn layouts_match_the_uapi() {
        assert_eq!(offset_of!(Create2Event<0>, name), 4);
        assert_eq!(offset_of!(Create2Event<0>, phys), 132);
        assert_eq!(offset_of!(Create2Event<0>, uniq), 196);
        assert_eq!(offset_of!(Create2Event<0>, rd_size), 260);
        assert_eq!(offset_of!(Create2Event<0>, bus), 262);
        assert_eq!(offset_of!(Create2Event<0>, vendor), 264);
        assert_eq!(offset_of!(Create2Event<0>, product), 268);
        assert_eq!(offset_of!(Create2Event<0>, version), 272);
        assert_eq!(offset_of!(Create2Event<0>, country), 276);
        assert_eq!(offset_of!(Create2Event<0>, rd_data), 280);
        assert_eq!(size_of::<Create2Event<KEYBOARD_RDESC_LEN>>(), 280 + KEYBOARD_RDESC.len());
        assert_eq!(size_of::<Create2Event<MOUSE_RDESC_LEN>>(), 280 + MOUSE_RDESC.len());
        assert_eq!(size_of::<Create2Event<OTHER_RDESC_LEN>>(), 280 + OTHER_RDESC.len());

        assert_eq!(size_of::<Input2Event>(), 4 + 2 + usize::from(REPORT_LEN));
        assert_eq!(size_of::<GetReportReplyEvent>(), 4 + 4 + 2 + 2 + usize::from(REPORT_LEN));
        assert_eq!(size_of::<GetReportErrorEvent>(), 4 + 4 + 2 + 2);
        assert_eq!(size_of::<SetReportReplyEvent>(), 4 + 4 + 2);
    }

    /// hid-input reads the battery from byte `1 + report_offset / 8`, i.e.
    /// after the report id, the 8 modifier bits and the key byte.
    #[test]
    fn battery_byte_where_hid_input_reads_it() {
        assert_eq!(offset_of!(BatteryReport, percent), 3);
        assert_eq!(offset_of!(BatteryReport, charging), 4);
    }

    #[test]
    fn kernel_events() {
        let open = [4, 0, 0, 0];
        let get_report = [9, 0, 0, 0, 42, 0, 0, 0, REPORT_ID, 2];
        let unknown = [6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

        assert!(matches!(KernelEvent::try_read_from_prefix(&open.repeat(3)), Ok((KernelEvent::Open, _))));
        assert!(matches!(
            KernelEvent::try_read_from_prefix(&[&get_report[..], &[0; 2]].concat()),
            Ok((KernelEvent::GetReport(r), _)) if r.id.get() == 42 && r.rnum == REPORT_ID && r.rtype == ReportType::Input
        ));
        assert!(KernelEvent::try_read_from_prefix(&unknown).is_err());
        assert!(KernelEvent::try_read_from_prefix(&open).is_err());
    }

    #[test]
    fn fixed_strings() {
        assert_eq!(fixed::<4>("ab"), *b"ab\0\0");
        assert_eq!(fixed::<4>("abcdef"), *b"abc\0");
        // "ž" is two bytes and would not fit before the NUL.
        assert_eq!(fixed::<4>("abž"), *b"ab\0\0");
    }
}
