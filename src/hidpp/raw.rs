//! Raw HID++ report and payload layouts, byte for byte as on the wire, and the
//! protocol values that appear in them.
//!
//! Only data definitions live here; behaviour is in the sibling modules.

use enum_map::Enum;
use std::num::NonZeroU8;
use zerocopy::byteorder::big_endian::U16 as U16Be;
use zerocopy::byteorder::little_endian::U16 as U16Le;
use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, TryFromBytes, Unaligned};

/// Parameter (and response payload) block of a long report.
pub type Params = [u8; 16];

/// Report id of a 7-byte short report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum ShortReportId {
    Short = 0x10,
}

/// Report id of a 20-byte long report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum LongReportId {
    Long = 0x11,
}

/// HID++ index of a device paired to a Bolt receiver. A Bolt receiver has six
/// pairing slots, numbered 1 to 6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum DeviceIndex {
    One = 1,
    Two = 2,
    Three = 3,
    Four = 4,
    Five = 5,
    Six = 6,
}

/// Device index addressing the receiver itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum ReceiverIndex {
    Receiver = 0xff,
}

/// Feature index slot marking a HID++ 2.0 error.
#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum Hidpp20ErrorMarker {
    Error = 0xff,
}

/// Function id in the high nibble, software id in the low nibble.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(transparent)]
pub struct FunctionSw(pub u8);

/// `[0x10, 0xff, sub id, 4 bytes]`: a short report from the receiver itself.
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct ReceiverReport {
    pub report_id: ShortReportId,
    pub device: ReceiverIndex,
    pub body: ReceiverBody,
}

/// Sub id (the discriminant) and payload of a short report from the receiver.
#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum ReceiverBody {
    SetRegister(RegisterReply) = 0x80,
    GetRegister(RegisterReply) = 0x81,
    Error(Hidpp10Error) = 0x8f,
}

/// `[0x10, device, sub id, 4 bytes]`: a short report about a paired device.
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct DeviceShortReport {
    pub report_id: ShortReportId,
    pub device: DeviceIndex,
    pub body: DeviceShortBody,
}

/// Sub id (the discriminant) and payload of a short report about a device.
#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum DeviceShortBody {
    Unpairing(Unpairing) = 0x40,
    Connection(DeviceConnection) = 0x41,
    Error(Hidpp10Error) = 0x8f,
}

/// Sub id 0x40: the device was unpaired from this slot.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct Unpairing {
    _rest: [u8; 4],
}

/// `[protocol, flags, wireless pid]` after sub id 0x41.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct DeviceConnection {
    _protocol: u8,
    pub flags: u8,
    pub wireless_pid: U16Le,
}

/// Flag in [`DeviceConnection::flags`]: the radio link is down.
pub const LINK_LOST: u8 = 0x40;

/// `[sub id of the request, address, code, 0]` after sub id 0x8f.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct Hidpp10Error {
    /// Byte 2 of the failed request; the feature index for HID++ 2.0 requests.
    pub request_sub_id: u8,
    /// Byte 3 of the failed request; the function and software id for HID++
    /// 2.0 requests, the register for register access.
    pub request_address: u8,
    /// A [`Hidpp10ErrorCode`], kept raw so unknown codes still parse.
    pub code: u8,
    _pad: u8,
}

/// HID++ 1.0 error codes.
#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum Hidpp10ErrorCode {
    Success = 0x00,
    InvalidSubId = 0x01,
    InvalidAddress = 0x02,
    InvalidValue = 0x03,
    ConnectFail = 0x04,
    TooManyDevices = 0x05,
    AlreadyExists = 0x06,
    Busy = 0x07,
    UnknownDevice = 0x08,
    ResourceError = 0x09,
    RequestUnavailable = 0x0a,
    InvalidParamValue = 0x0b,
    WrongPinCode = 0x0c,
}

/// Sub id of a HID++ 1.0 short register access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum RegisterAccess {
    SetShort = 0x80,
    GetShort = 0x81,
}

/// Receiver registers we access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum Register {
    /// Which notifications the receiver sends.
    Notifications = 0x00,
}

/// Bits in the second byte of [`Register::Notifications`]: wireless (device
/// connection) notifications and "software present", the value
/// hid-logitech-dj writes.
pub const NOTIFY_WIRELESS_SOFTWARE_PRESENT: [u8; 3] = [0x00, 0x09, 0x00];

/// `[0x10, 0xff, 0x80/0x81, register, 3 value bytes]`: access a receiver register.
#[derive(Debug, Clone, Copy, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct RegisterRequest {
    pub report_id: ShortReportId,
    pub device: ReceiverIndex,
    pub access: RegisterAccess,
    pub register: Register,
    pub value: [u8; 3],
}

/// `[register, 3 value bytes]` after sub id 0x80/0x81.
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct RegisterReply {
    pub register: Register,
    pub value: [u8; 3],
}

/// HID++ 2.0 long report: requests, responses and device events.
///
/// Every [`Hidpp20Error`] also parses as one of these, since any feature
/// index is valid here.
#[derive(Debug, Clone, Copy, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct LongReport {
    pub report_id: LongReportId,
    pub device: DeviceIndex,
    pub feature_index: u8,
    pub function_sw: FunctionSw,
    pub params: Params,
}

/// `[0x11, device, 0xff, feature index, function|sw, code, ..]`
#[derive(Debug, Clone, Copy, TryFromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct Hidpp20Error {
    _report_id: LongReportId,
    pub device: DeviceIndex,
    _marker: Hidpp20ErrorMarker,
    pub feature_index: u8,
    pub function_sw: FunctionSw,
    /// A [`Hidpp20ErrorCode`], kept raw so unknown codes still parse.
    pub code: u8,
    _rest: [u8; 14],
}

/// HID++ 2.0 error codes.
#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum Hidpp20ErrorCode {
    NoError = 0x00,
    Unknown = 0x01,
    InvalidArgument = 0x02,
    OutOfRange = 0x03,
    HardwareError = 0x04,
    NotAllowed = 0x05,
    InvalidFeatureIndex = 0x06,
    InvalidFunctionId = 0x07,
    Busy = 0x08,
    Unsupported = 0x09,
}

/// HID++ 2.0 features we use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum FeatureId {
    DeviceInformation = 0x0003,
    DeviceName = 0x0005,
    BatteryStatus = 0x1000,
    UnifiedBattery = 0x1004,
}

/// Functions of the Root feature (0x0000, always at index 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RootFunction {
    GetFeature = 0,
}

/// Functions of DeviceInformation (0x0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DeviceInformationFunction {
    GetDeviceInfo = 0,
}

/// Functions of DeviceName (0x0005).
#[expect(clippy::enum_variant_names, reason = "named like the HID++ functions")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DeviceNameFunction {
    GetCount = 0,
    GetName = 1,
    GetType = 2,
}

/// Functions of BatteryStatus (0x1000).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BatteryStatusFunction {
    GetLevelStatus = 0,
}

/// Functions of UnifiedBattery (0x1004).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UnifiedBatteryFunction {
    GetCapabilities = 0,
    GetStatus = 1,
}

/// A request without parameters.
#[derive(Debug, Clone, Copy, Default, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct NoParams {
    _zero: Params,
}

/// Root GetFeature request.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct GetFeatureRequest {
    pub feature: U16Be,
    pub _zero: [u8; 14],
}

/// Root GetFeature response.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct FeatureInfo {
    /// `None` if the feature is not supported (index 0 is always Root).
    pub index: Option<NonZeroU8>,
    _flags: u8,
    _version: u8,
    _rest: [u8; 13],
}

/// DeviceInformation GetDeviceInfo response.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct DeviceInfo {
    _entity_count: u8,
    /// Unique per device; the kernel's hid-logitech-hidpp uses it as `uniq`.
    pub unit_id: [u8; 4],
    _rest: [u8; 11],
}

/// DeviceName GetCount response.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct NameLength {
    pub length: u8,
    _rest: [u8; 15],
}

/// DeviceName GetName request.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct GetNameRequest {
    pub offset: u8,
    pub _zero: [u8; 15],
}

/// DeviceName GetName response: up to 16 characters of the name.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct NameChunk {
    pub chars: Params,
}

/// DeviceName GetType response.
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct DeviceTypeReply {
    pub kind: DeviceKind,
    _rest: [u8; 15],
}

/// What kind of device it is (DeviceName GetType).
#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum DeviceKind {
    Keyboard = 0,
    RemoteControl = 1,
    Numpad = 2,
    Mouse = 3,
    Trackpad = 4,
    Trackball = 5,
    Presenter = 6,
    Receiver = 7,
}

/// UnifiedBattery GetCapabilities response.
#[derive(Debug, Clone, Copy, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct UnifiedBatteryCapabilities {
    /// `UNIFIED_LEVEL_*` bits the device can report.
    pub supported_levels: u8,
    /// `UNIFIED_FLAG_*` bits.
    pub flags: u8,
    _rest: [u8; 14],
}

/// [`UnifiedBatteryCapabilities::flags`]: the device reports a percentage.
pub const UNIFIED_FLAG_STATE_OF_CHARGE: u8 = 0x02;

/// Level bits in [`UnifiedBatteryStatus::level`].
pub const UNIFIED_LEVEL_CRITICAL: u8 = 0x01;
pub const UNIFIED_LEVEL_LOW: u8 = 0x02;
pub const UNIFIED_LEVEL_GOOD: u8 = 0x04;
pub const UNIFIED_LEVEL_FULL: u8 = 0x08;

/// UnifiedBattery GetStatus response and battery event.
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct UnifiedBatteryStatus {
    /// Percent; only meaningful with [`UNIFIED_FLAG_STATE_OF_CHARGE`].
    pub state_of_charge: u8,
    /// `UNIFIED_LEVEL_*` bits.
    pub level: u8,
    pub charging: UnifiedChargingStatus,
    _external_power: u8,
    _rest: [u8; 12],
}

#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum UnifiedChargingStatus {
    Discharging = 0,
    Charging = 1,
    ChargingSlow = 2,
    Complete = 3,
    Error = 4,
}

/// BatteryStatus GetLevelStatus response and battery event.
#[derive(Debug, Clone, Copy, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(C)]
pub struct BatteryLevelStatus {
    /// Percent while discharging; 0 (unknown) in every other state.
    pub discharge_level: u8,
    _next_level: u8,
    pub status: BatteryStatus,
    _rest: [u8; 13],
}

#[expect(dead_code, reason = "only ever constructed by zerocopy from received bytes")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, TryFromBytes, KnownLayout, Immutable, Unaligned)]
#[repr(u8)]
pub enum BatteryStatus {
    Discharging = 0,
    Recharging = 1,
    AlmostFull = 2,
    Full = 3,
    SlowRecharge = 4,
    InvalidBattery = 5,
    ThermalError = 6,
    ChargingError = 7,
}
