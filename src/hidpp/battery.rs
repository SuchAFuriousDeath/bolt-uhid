//! Battery features and what their reports mean.

use super::raw::{
    BatteryLevelStatus, BatteryStatus, Params, UNIFIED_LEVEL_CRITICAL, UNIFIED_LEVEL_FULL, UNIFIED_LEVEL_GOOD,
    UNIFIED_LEVEL_LOW, UnifiedBatteryStatus, UnifiedChargingStatus,
};
use crate::percent::Percent;
use std::fmt;
use std::num::NonZeroU8;
use zerocopy::TryFromBytes;

/// Rough percentages for devices that only report a level. The kernel's
/// hid-logitech-hidpp exposes only a capacity level for them, but a virtual
/// HID battery can only carry a percentage.
const LEVEL_PERCENT: [(u8, Percent); 4] = [
    (UNIFIED_LEVEL_FULL, Percent::P100),
    (UNIFIED_LEVEL_GOOD, Percent::P50),
    (UNIFIED_LEVEL_LOW, Percent::P20),
    (UNIFIED_LEVEL_CRITICAL, Percent::P5),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeState {
    Discharging,
    Charging,
    Full,
    /// On external power but not charging, e.g. after a charging error.
    NotCharging,
}

impl fmt::Display for ChargeState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Discharging => "discharging",
            Self::Charging => "charging",
            Self::Full => "full",
            Self::NotCharging => "not charging",
        })
    }
}

/// What a device says about its battery. `percent` is `None` when the device
/// does not know it right now, e.g. 0x1000 devices while charging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub percent: Option<Percent>,
    pub state: ChargeState,
}

impl fmt::Display for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.percent {
            Some(percent) => write!(f, "{percent} {}", self.state),
            None => write!(f, "unknown level, {}", self.state),
        }
    }
}

/// Which battery feature a device has, and at which index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryFeature {
    /// UnifiedBattery (0x1004). `levels_only` if the device reports no
    /// percentage, only a coarse level.
    Unified { index: NonZeroU8, levels_only: bool },
    /// BatteryStatus (0x1000).
    Status { index: NonZeroU8 },
}

impl BatteryFeature {
    pub const fn index(self) -> NonZeroU8 {
        match self {
            Self::Unified { index, .. } | Self::Status { index } => index,
        }
    }

    /// The reading in the parameters of a battery event from this feature;
    /// `None` if they are malformed.
    pub fn parse_event(self, params: &Params) -> Option<Reading> {
        match self {
            Self::Unified { levels_only, .. } => {
                UnifiedBatteryStatus::try_read_from_bytes(params).ok().map(|s| unified_reading(s, levels_only))
            }
            Self::Status { .. } => BatteryLevelStatus::try_read_from_bytes(params).ok().map(level_status_reading),
        }
    }
}

impl fmt::Display for BatteryFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unified { index, levels_only: false } => write!(f, "UnifiedBattery at index {index}"),
            Self::Unified { index, levels_only: true } => write!(f, "UnifiedBattery (levels only) at index {index}"),
            Self::Status { index } => write!(f, "BatteryStatus at index {index}"),
        }
    }
}

pub(super) fn unified_reading(status: UnifiedBatteryStatus, levels_only: bool) -> Reading {
    let state = match status.charging {
        UnifiedChargingStatus::Discharging => ChargeState::Discharging,
        UnifiedChargingStatus::Charging | UnifiedChargingStatus::ChargingSlow => ChargeState::Charging,
        UnifiedChargingStatus::Complete => ChargeState::Full,
        UnifiedChargingStatus::Error => ChargeState::NotCharging,
    };

    let percent = match (state, levels_only) {
        (ChargeState::Full, _) => Some(Percent::P100),
        (_, true) => level_percent(status.level),
        (_, false) => Some(Percent::saturating(status.state_of_charge)),
    };

    Reading { percent, state }
}

pub(super) fn level_status_reading(status: BatteryLevelStatus) -> Reading {
    let state = match status.status {
        BatteryStatus::Discharging => ChargeState::Discharging,
        BatteryStatus::Recharging | BatteryStatus::AlmostFull | BatteryStatus::SlowRecharge => ChargeState::Charging,
        BatteryStatus::Full => ChargeState::Full,
        BatteryStatus::InvalidBattery | BatteryStatus::ThermalError | BatteryStatus::ChargingError => {
            ChargeState::NotCharging
        }
    };

    // The level is only known while discharging; otherwise it reads 0.
    let percent = match state {
        ChargeState::Full => Some(Percent::P100),
        ChargeState::Discharging => Some(Percent::saturating(status.discharge_level)),
        ChargeState::Charging | ChargeState::NotCharging => None,
    };

    Reading { percent, state }
}

/// The highest level bit set, as a rough percentage.
fn level_percent(level: u8) -> Option<Percent> {
    LEVEL_PERCENT.into_iter().find(|(bit, _)| level & bit != 0).map(|(_, percent)| percent)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: NonZeroU8 = NonZeroU8::new(8).unwrap();

    fn params(first: [u8; 4]) -> Params {
        let mut params = Params::default();

        params[..4].copy_from_slice(&first);

        params
    }

    fn unified(first: [u8; 4], levels_only: bool) -> Option<Reading> {
        BatteryFeature::Unified { index: INDEX, levels_only }.parse_event(&params(first))
    }

    fn status(first: [u8; 4]) -> Option<Reading> {
        BatteryFeature::Status { index: INDEX }.parse_event(&params(first))
    }

    fn reading(percent: Option<u8>, state: ChargeState) -> Option<Reading> {
        Some(Reading { percent: percent.map(Percent::saturating), state })
    }

    #[test]
    fn unified_with_state_of_charge() {
        assert_eq!(unified([95, 0x08, 0, 0], false), reading(Some(95), ChargeState::Discharging));
        assert_eq!(unified([40, 0x04, 1, 1], false), reading(Some(40), ChargeState::Charging));
        assert_eq!(unified([41, 0x04, 2, 1], false), reading(Some(41), ChargeState::Charging));
        assert_eq!(unified([99, 0x08, 3, 1], false), reading(Some(100), ChargeState::Full));
        assert_eq!(unified([50, 0x04, 4, 1], false), reading(Some(50), ChargeState::NotCharging));
        // A real 0 % is kept.
        assert_eq!(unified([0, 0x01, 0, 0], false), reading(Some(0), ChargeState::Discharging));
        // Out-of-range percentages are clamped.
        assert_eq!(unified([150, 0x08, 0, 0], false), reading(Some(100), ChargeState::Discharging));
    }

    #[test]
    fn unified_levels_only() {
        assert_eq!(unified([0, 0x08, 0, 0], true), reading(Some(100), ChargeState::Discharging));
        assert_eq!(unified([0, 0x04, 0, 0], true), reading(Some(50), ChargeState::Discharging));
        assert_eq!(unified([0, 0x02, 1, 1], true), reading(Some(20), ChargeState::Charging));
        assert_eq!(unified([0, 0x01, 0, 0], true), reading(Some(5), ChargeState::Discharging));
        assert_eq!(unified([0, 0x00, 0, 0], true), reading(None, ChargeState::Discharging));
    }

    #[test]
    fn unified_unknown_charging_status_is_malformed() {
        assert_eq!(unified([50, 0x04, 5, 0], false), None);
    }

    #[test]
    fn battery_status() {
        assert_eq!(status([60, 50, 0, 0]), reading(Some(60), ChargeState::Discharging));
        assert_eq!(status([0, 0, 1, 0]), reading(None, ChargeState::Charging));
        assert_eq!(status([0, 0, 2, 0]), reading(None, ChargeState::Charging));
        assert_eq!(status([0, 0, 3, 0]), reading(Some(100), ChargeState::Full));
        assert_eq!(status([0, 0, 4, 0]), reading(None, ChargeState::Charging));
        assert_eq!(status([0, 0, 6, 0]), reading(None, ChargeState::NotCharging));
        assert_eq!(status([0, 0, 8, 0]), None);
    }

    #[test]
    fn display() {
        assert_eq!(
            Reading { percent: Some(Percent::P95), state: ChargeState::Discharging }.to_string(),
            "95% discharging"
        );
        assert_eq!(Reading { percent: None, state: ChargeState::Charging }.to_string(), "unknown level, charging");
        assert_eq!(
            BatteryFeature::Unified { index: INDEX, levels_only: false }.to_string(),
            "UnifiedBattery at index 8"
        );
    }
}
