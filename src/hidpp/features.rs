//! What we ask the paired devices: which features they have, their name,
//! kind and unit id, and their battery.

use super::battery::{BatteryFeature, Reading, level_status_reading, unified_reading};
use super::calls::{
    GetDeviceInfo, GetDeviceType, GetFeature, GetLevelStatus, GetName, GetNameLength, GetUnifiedCapabilities,
    GetUnifiedStatus,
};
use super::raw::{DeviceIndex, DeviceKind, FeatureId, NameChunk, UNIFIED_FLAG_STATE_OF_CHARGE};
use super::transport::{CallError, ROOT_INDEX, Session};
use crate::wait::Background;
use std::fmt;
use std::num::NonZeroU8;
use thiserror::Error;

/// Characters per DeviceName GetName reply.
const NAME_CHUNK: usize = 16;

/// A device's unit id: unique per device, stable across pairings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitId(pub [u8; 4]);

impl fmt::Display for UnitId {
    /// Lowercase hex like the kernel's `%4phD`, which hid-logitech-hidpp uses
    /// for the device's `uniq`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

#[derive(Debug, Error)]
pub enum FeatureIndexError {
    #[error("cannot look up feature {feature:?}")]
    Call {
        feature: FeatureId,
        #[source]
        source: CallError,
    },
}

#[derive(Debug, Error)]
pub enum FindBatteryError {
    #[error(transparent)]
    Lookup(#[from] FeatureIndexError),
    #[error("cannot read the UnifiedBattery capabilities")]
    Capabilities(#[source] CallError),
}

#[derive(Debug, Error)]
pub enum ReadBatteryError {
    #[error("cannot read the battery ({feature})")]
    Call {
        feature: BatteryFeature,
        #[source]
        source: CallError,
    },
}

#[derive(Debug, Error)]
pub enum DeviceNameError {
    #[error(transparent)]
    Lookup(#[from] FeatureIndexError),
    #[error("cannot read the length of the name")]
    Length(#[source] CallError),
    #[error("cannot read the name at offset {offset}")]
    Chunk {
        offset: u8,
        #[source]
        source: CallError,
    },
}

#[derive(Debug, Error)]
pub enum DeviceKindError {
    #[error(transparent)]
    Lookup(#[from] FeatureIndexError),
    #[error("cannot read the device type")]
    Call(#[source] CallError),
}

#[derive(Debug, Error)]
pub enum UnitIdError {
    #[error(transparent)]
    Lookup(#[from] FeatureIndexError),
    #[error("cannot read the device information")]
    Call(#[source] CallError),
}

impl<B: Background> Session<'_, B> {
    /// Index of `feature` on device `dev`, `None` if unsupported.
    pub fn feature_index(
        &mut self,
        dev: DeviceIndex,
        feature: FeatureId,
    ) -> Result<Option<NonZeroU8>, FeatureIndexError> {
        self.call(dev, ROOT_INDEX, &GetFeature(feature))
            .map(|info| info.index)
            .map_err(|source| FeatureIndexError::Call { feature, source })
    }

    /// The device's battery feature, preferring UnifiedBattery; `None` if it
    /// has none.
    pub fn find_battery(&mut self, dev: DeviceIndex) -> Result<Option<BatteryFeature>, FindBatteryError> {
        if let Some(index) = self.feature_index(dev, FeatureId::UnifiedBattery)? {
            let capabilities =
                self.call(dev, index.get(), &GetUnifiedCapabilities).map_err(FindBatteryError::Capabilities)?;

            let levels_only = capabilities.flags & UNIFIED_FLAG_STATE_OF_CHARGE == 0;

            return Ok(Some(BatteryFeature::Unified { index, levels_only }));
        }

        Ok(self.feature_index(dev, FeatureId::BatteryStatus)?.map(|index| BatteryFeature::Status { index }))
    }

    pub fn read_battery(&mut self, dev: DeviceIndex, feature: BatteryFeature) -> Result<Reading, ReadBatteryError> {
        let index = feature.index().get();

        match feature {
            BatteryFeature::Unified { levels_only, .. } => {
                self.call(dev, index, &GetUnifiedStatus).map(|status| unified_reading(status, levels_only))
            }
            BatteryFeature::Status { .. } => self.call(dev, index, &GetLevelStatus).map(level_status_reading),
        }
        .map_err(|source| ReadBatteryError::Call { feature, source })
    }

    /// The device's name; `None` if it has no DeviceName feature or an empty name.
    pub fn device_name(&mut self, dev: DeviceIndex) -> Result<Option<Box<str>>, DeviceNameError> {
        let Some(index) = self.feature_index(dev, FeatureId::DeviceName)? else {
            return Ok(None);
        };

        let length = self.call(dev, index.get(), &GetNameLength).map_err(DeviceNameError::Length)?.length;

        let chunks = (0..length)
            .step_by(NAME_CHUNK)
            .map(|offset| {
                self.call(dev, index.get(), &GetName { offset })
                    .map_err(|source| DeviceNameError::Chunk { offset, source })
            })
            .collect::<Result<Vec<NameChunk>, _>>()?;

        Ok(Some(assemble_name(&chunks, length)).filter(|name| !name.is_empty()))
    }

    /// What kind of device it is; `None` if it has no DeviceName feature.
    pub fn device_kind(&mut self, dev: DeviceIndex) -> Result<Option<DeviceKind>, DeviceKindError> {
        let Some(index) = self.feature_index(dev, FeatureId::DeviceName)? else {
            return Ok(None);
        };

        self.call(dev, index.get(), &GetDeviceType).map(|reply| Some(reply.kind)).map_err(DeviceKindError::Call)
    }

    /// The device's unit id; `None` if it has no DeviceInformation feature.
    pub fn unit_id(&mut self, dev: DeviceIndex) -> Result<Option<UnitId>, UnitIdError> {
        let Some(index) = self.feature_index(dev, FeatureId::DeviceInformation)? else {
            return Ok(None);
        };

        self.call(dev, index.get(), &GetDeviceInfo).map(|info| Some(UnitId(info.unit_id))).map_err(UnitIdError::Call)
    }
}

/// The first `length` characters of the chunks, without trailing NULs.
fn assemble_name(chunks: &[NameChunk], length: u8) -> Box<str> {
    let bytes = Vec::from_iter(chunks.iter().flat_map(|chunk| chunk.chars).take(usize::from(length)));

    String::from_utf8_lossy(&bytes).trim_end_matches('\0').into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunks(name: &str) -> Vec<NameChunk> {
        Vec::from_iter(name.as_bytes().chunks(NAME_CHUNK).map(|part| {
            let mut chars = [0; NAME_CHUNK];

            chars.iter_mut().zip(part).for_each(|(c, b)| *c = *b);

            NameChunk { chars }
        }))
    }

    #[test]
    fn names_of_various_lengths() {
        assert_eq!(&*assemble_name(&[], 0), "");
        assert_eq!(&*assemble_name(&chunks("MX Keys S"), 9), "MX Keys S");
        assert_eq!(&*assemble_name(&chunks("exactly sixteen!"), 16), "exactly sixteen!");
        assert_eq!(&*assemble_name(&chunks("seventeen chars!!"), 17), "seventeen chars!!");

        let long = "x".repeat(255);

        assert_eq!(&*assemble_name(&chunks(&long), 255), long.as_str());
    }

    #[test]
    fn name_stops_at_length_and_trailing_nuls() {
        assert_eq!(&*assemble_name(&chunks("MX Keys S and junk"), 9), "MX Keys S");
        assert_eq!(&*assemble_name(&chunks("MX\0\0"), 4), "MX");
    }

    #[test]
    fn unit_id_like_the_kernel() {
        assert_eq!(UnitId([0xac, 0xf8, 0x7f, 0x94]).to_string(), "acf87f94");
    }
}
