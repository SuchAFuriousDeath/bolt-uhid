//! Raw uhid event layouts, mirroring `struct uhid_event` from <linux/uhid.h>.
//!
//! Only data definitions live here; behaviour is in [`super`].
//!
//! The events we write are cut off after their payload: uhid zero-fills
//! whatever a write leaves out, so there is no need to send all 4376 bytes.
//! Each one must go out in a single write(): uhid has no write_iter, so
//! writev() would split it into several events. The kernel's structs are
//! packed and use native byte order; so are ours.

use crate::percent::Percent;
use zerocopy::byteorder::native_endian::{U16, U32, U64};
use zerocopy::{Immutable, IntoBytes, KnownLayout, TryFromBytes, Unaligned};

/// `UHID_CREATE2`
#[derive(Clone, Copy, IntoBytes, Immutable)]
#[repr(u32)]
pub enum Create2Kind {
    Create2 = 11,
}

/// `UHID_INPUT2`
#[derive(Clone, Copy, IntoBytes, Immutable)]
#[repr(u32)]
pub enum Input2Kind {
    Input2 = 12,
}

/// `UHID_GET_REPORT_REPLY`
#[derive(Clone, Copy, IntoBytes, Immutable)]
#[repr(u32)]
pub enum GetReportReplyKind {
    GetReportReply = 10,
}

/// `UHID_SET_REPORT_REPLY`
#[derive(Clone, Copy, IntoBytes, Immutable)]
#[repr(u32)]
pub enum SetReportReplyKind {
    SetReportReply = 14,
}

/// Bus type of the virtual device (`BUS_VIRTUAL` from <linux/input.h>).
#[derive(Clone, Copy, IntoBytes, Immutable)]
#[repr(u16)]
pub enum Bus {
    Virtual = 0x06,
}

/// `UHID_CREATE2` + `struct uhid_create2_req`, with an `N`-byte report descriptor.
#[derive(IntoBytes, Immutable)]
#[repr(C, packed)]
pub struct Create2Event<const N: usize> {
    pub kind: Create2Kind,
    pub name: [u8; 128],
    pub phys: [u8; 64],
    pub uniq: [u8; 64],
    pub rd_size: U16,
    pub bus: Bus,
    pub vendor: U32,
    pub product: U32,
    pub version: U32,
    pub country: U32,
    pub rd_data: [u8; N],
}

/// The input report described by our report descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, IntoBytes, Immutable, Unaligned)]
#[repr(C)]
pub struct BatteryReport {
    pub report_id: u8,
    /// Never pressed; only there so hid-input claims the device. The
    /// buttons for a mouse.
    pub modifiers: u8,
    /// No key pressed (0) for a keyboard, X and Y (0) for a mouse, padding
    /// otherwise.
    pub key: u8,
    pub percent: Percent,
    pub charging: u8,
}

/// `UHID_INPUT2` + `struct uhid_input2_req` carrying one `BatteryReport`.
#[derive(IntoBytes, Immutable)]
#[repr(C, packed)]
pub struct Input2Event {
    pub kind: Input2Kind,
    pub size: U16,
    pub data: BatteryReport,
}

/// `UHID_GET_REPORT_REPLY` + `struct uhid_get_report_reply_req` carrying one
/// `BatteryReport`.
#[derive(IntoBytes, Immutable)]
#[repr(C, packed)]
pub struct GetReportReplyEvent {
    pub kind: GetReportReplyKind,
    pub id: U32,
    pub err: U16,
    pub size: U16,
    pub data: BatteryReport,
}

/// `UHID_GET_REPORT_REPLY` + `struct uhid_get_report_reply_req` refusing the
/// request, without data.
#[derive(IntoBytes, Immutable)]
#[repr(C, packed)]
pub struct GetReportErrorEvent {
    pub kind: GetReportReplyKind,
    pub id: U32,
    pub err: U16,
    pub size: U16,
}

/// `UHID_SET_REPORT_REPLY` + `struct uhid_set_report_reply_req`.
#[derive(IntoBytes, Immutable)]
#[repr(C, packed)]
pub struct SetReportReplyEvent {
    pub kind: SetReportReplyKind,
    pub id: U32,
    pub err: U16,
}

/// Events the kernel queues for us, read from /dev/uhid. Only the kinds we
/// care about; each variant holds just the start of its payload, which is all
/// we read. Other kinds fail to parse and are ignored.
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable)]
#[repr(u32)]
#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
pub enum KernelEvent {
    Start(StartRequest) = 2,
    Stop = 3,
    Open = 4,
    Close = 5,
    GetReport(GetReportRequest) = 9,
    SetReport(SetReportRequest) = 13,
}

/// `struct uhid_start_req`
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct StartRequest {
    pub dev_flags: U64,
}

/// `struct uhid_get_report_req`
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct GetReportRequest {
    pub id: U32,
    pub rnum: u8,
    pub rtype: ReportType,
}

/// `struct uhid_set_report_req` without its data.
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct SetReportRequest {
    pub id: U32,
    pub rnum: u8,
    pub rtype: ReportType,
    pub size: U16,
}

/// `enum uhid_report_type`
#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum ReportType {
    Feature = 0,
    Output = 1,
    Input = 2,
}
