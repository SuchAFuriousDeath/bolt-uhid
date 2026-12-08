//! The HID++ 2.0 function calls we make: each one knows its function id, how
//! to encode its parameters and what its reply looks like.

use super::raw::{
    BatteryLevelStatus, BatteryStatusFunction, DeviceInfo, DeviceInformationFunction, DeviceNameFunction,
    DeviceTypeReply, FeatureId, FeatureInfo, GetFeatureRequest, GetNameRequest, NameChunk, NameLength, NoParams,
    Params, RootFunction, UnifiedBatteryCapabilities, UnifiedBatteryFunction, UnifiedBatteryStatus,
};
use zerocopy::TryFromBytes;
use zerocopy::byteorder::big_endian::U16 as U16Be;

/// A HID++ 2.0 function call on some feature.
pub trait Call {
    /// The function id within the feature.
    const FUNCTION: u8;

    /// The layout of the reply's parameter block.
    type Reply: TryFromBytes;

    fn params(&self) -> Params;
}

impl GetFeatureRequest {
    fn new(feature: FeatureId) -> Self {
        Self { feature: U16Be::new(feature as u16), _zero: [0; 14] }
    }
}

impl GetNameRequest {
    fn new(offset: u8) -> Self {
        Self { offset, _zero: [0; 15] }
    }
}

/// Root: at which index the device has a feature, if at all.
pub struct GetFeature(pub FeatureId);

impl Call for GetFeature {
    const FUNCTION: u8 = RootFunction::GetFeature as u8;

    type Reply = FeatureInfo;

    fn params(&self) -> Params {
        zerocopy::transmute!(GetFeatureRequest::new(self.0))
    }
}

/// DeviceInformation: unit id and friends.
pub struct GetDeviceInfo;

impl Call for GetDeviceInfo {
    const FUNCTION: u8 = DeviceInformationFunction::GetDeviceInfo as u8;

    type Reply = DeviceInfo;

    fn params(&self) -> Params {
        zerocopy::transmute!(NoParams::default())
    }
}

/// DeviceName: length of the name.
pub struct GetNameLength;

impl Call for GetNameLength {
    const FUNCTION: u8 = DeviceNameFunction::GetCount as u8;

    type Reply = NameLength;

    fn params(&self) -> Params {
        zerocopy::transmute!(NoParams::default())
    }
}

/// DeviceName: up to 16 characters of the name, starting at `offset`.
pub struct GetName {
    pub offset: u8,
}

impl Call for GetName {
    const FUNCTION: u8 = DeviceNameFunction::GetName as u8;

    type Reply = NameChunk;

    fn params(&self) -> Params {
        zerocopy::transmute!(GetNameRequest::new(self.offset))
    }
}

/// DeviceName: what kind of device it is.
pub struct GetDeviceType;

impl Call for GetDeviceType {
    const FUNCTION: u8 = DeviceNameFunction::GetType as u8;

    type Reply = DeviceTypeReply;

    fn params(&self) -> Params {
        zerocopy::transmute!(NoParams::default())
    }
}

/// UnifiedBattery: whether the device reports a percentage or only levels.
pub struct GetUnifiedCapabilities;

impl Call for GetUnifiedCapabilities {
    const FUNCTION: u8 = UnifiedBatteryFunction::GetCapabilities as u8;

    type Reply = UnifiedBatteryCapabilities;

    fn params(&self) -> Params {
        zerocopy::transmute!(NoParams::default())
    }
}

/// UnifiedBattery: the battery state.
pub struct GetUnifiedStatus;

impl Call for GetUnifiedStatus {
    const FUNCTION: u8 = UnifiedBatteryFunction::GetStatus as u8;

    type Reply = UnifiedBatteryStatus;

    fn params(&self) -> Params {
        zerocopy::transmute!(NoParams::default())
    }
}

/// BatteryStatus: the battery state.
pub struct GetLevelStatus;

impl Call for GetLevelStatus {
    const FUNCTION: u8 = BatteryStatusFunction::GetLevelStatus as u8;

    type Reply = BatteryLevelStatus;

    fn params(&self) -> Params {
        zerocopy::transmute!(NoParams::default())
    }
}
