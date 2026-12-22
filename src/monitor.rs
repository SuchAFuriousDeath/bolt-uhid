//! Tracks the devices paired to the receiver and mirrors their batteries into
//! uhid devices.

use crate::errors::print_error;
use crate::hidpp::{
    BatteryFeature, Bolt, ChargeState, DeviceIndex, DeviceKind, DeviceKindError, DeviceNameError, Event,
    FindBatteryError, ReadBatteryError, ReadError, Reading, Session, UnitId, UnitIdError,
};
use crate::percent::Percent;
use crate::uhid::{CreateError, HandleKernelEventError, ReportError, Shape, UhidBattery};
use crate::wait::Background;
use enum_map::EnumMap;
use std::borrow::Cow;
use std::convert::Infallible;
use std::error::Error;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};
use thiserror::Error;

const LOGITECH_VENDOR: u32 = 0x046d;
const BOLT_PRODUCT: u32 = 0xc548;

#[derive(Debug, Error)]
pub enum MonitorError {
    #[error("lost contact with the receiver")]
    Read(#[from] ReadError),
}

impl MonitorError {
    pub fn receiver_unplugged(&self) -> bool {
        let Self::Read(e) = self;

        e.is_unplugged()
    }
}

#[derive(Debug, Error)]
enum DiscoverError {
    #[error("cannot discover device {dev}")]
    Battery {
        dev: DeviceIndex,
        #[source]
        source: FindBatteryError,
    },
}

#[derive(Debug, Error)]
enum IdentifyError {
    #[error("cannot read the name of device {dev}")]
    Name {
        dev: DeviceIndex,
        #[source]
        source: DeviceNameError,
    },
    #[error("cannot read the kind of device {dev}")]
    Kind {
        dev: DeviceIndex,
        #[source]
        source: DeviceKindError,
    },
    #[error("cannot read the unit id of device {dev}")]
    UnitId {
        dev: DeviceIndex,
        #[source]
        source: UnitIdError,
    },
}

#[derive(Debug, Error)]
enum PollBatteryError {
    #[error("device {dev}")]
    Read {
        dev: DeviceIndex,
        #[source]
        source: ReadBatteryError,
    },
}

#[derive(Debug, Error)]
enum PublishError {
    #[error("cannot create the virtual battery of device {dev}")]
    Create {
        dev: DeviceIndex,
        #[source]
        source: CreateError,
    },
    #[error("cannot update the virtual battery of device {dev}")]
    Report {
        dev: DeviceIndex,
        #[source]
        source: ReportError,
    },
}

impl PublishError {
    fn device_is_gone(&self) -> bool {
        match self {
            Self::Report { source, .. } => source.device_is_gone(),
            Self::Create { .. } => false,
        }
    }
}

#[derive(Debug, Error)]
enum ServeError {
    #[error("virtual battery of device {dev}")]
    Handle {
        dev: DeviceIndex,
        #[source]
        source: HandleKernelEventError,
    },
}

/// How the monitor reports and publishes.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Only print battery readings, create no uhid devices.
    pub dry_run: bool,
    /// Print diagnostics (device errors, link changes).
    pub verbose: bool,
    /// Name of the receiver's node, to tell apart devices without a unit id.
    pub receiver: Box<str>,
}

impl Settings {
    fn debug(&self, e: &dyn Error) {
        if self.verbose {
            print_error(e);
        }
    }
}

struct Tracked {
    feature: BatteryFeature,
    name: Option<Box<str>>,
    kind: Option<DeviceKind>,
    unit_id: Option<UnitId>,
    /// Wireless product id from the last connection notification; tells us
    /// when a different device was paired into the same slot.
    wireless_pid: Option<u16>,
    /// The last reading published, with the percentage filled in.
    last: Option<Reading>,
}

impl Tracked {
    fn display_name(&self, dev: DeviceIndex) -> Cow<'_, str> {
        self.name.as_deref().map_or_else(|| Cow::Owned(format!("Bolt device {dev}")), Cow::Borrowed)
    }

    /// How the virtual device presents itself: as a keyboard for keyboards
    /// and numpads, as a mouse for mice and trackballs, so UPower lists the
    /// battery as theirs.
    fn shape(&self) -> Shape {
        match self.kind {
            Some(DeviceKind::Keyboard | DeviceKind::Numpad) => Shape::Keyboard,
            Some(DeviceKind::Mouse | DeviceKind::Trackball) => Shape::Mouse,
            _ => Shape::Other,
        }
    }

    /// Unique per device: the unit id, like the kernel's `uniq`, or else the
    /// receiver and slot.
    fn uniq(&self, dev: DeviceIndex, settings: &Settings) -> String {
        self.unit_id.map_or_else(|| format!("{}-{dev}", settings.receiver), |id| id.to_string())
    }
}

/// The virtual batteries, by slot. Served while waiting for the receiver, so
/// their kernel requests never time out.
#[derive(Default)]
struct Batteries(EnumMap<DeviceIndex, Option<UhidBattery>>);

impl Background for Batteries {
    type Key = DeviceIndex;

    fn fds(&self) -> impl Iterator<Item = (DeviceIndex, BorrowedFd<'_>)> {
        self.0.iter().filter_map(|(dev, slot)| Some((dev, slot.as_ref()?.as_fd())))
    }

    fn serve(&mut self, ready: impl Iterator<Item = DeviceIndex>) {
        ready.for_each(|dev| serve_battery(dev, &mut self.0[dev]));
    }
}

fn serve_battery(dev: DeviceIndex, slot: &mut Option<UhidBattery>) {
    if let Some(uhid) = slot
        && let Err(source) = uhid.handle_kernel_event()
    {
        print_error(&ServeError::Handle { dev, source });
    }
}

pub struct Monitor {
    bolt: Bolt,
    devices: EnumMap<DeviceIndex, Option<Tracked>>,
    batteries: Batteries,
    settings: Settings,
}

impl Monitor {
    pub fn new(bolt: Bolt, settings: Settings) -> Self {
        Self { bolt, devices: EnumMap::default(), batteries: Batteries::default(), settings }
    }

    /// Make sure the receiver sends notifications, discover devices that are
    /// not tracked yet, then read and publish every battery.
    pub fn refresh_all(&mut self) {
        // A dry run only reads.
        if !self.settings.dry_run
            && let Err(e) = self.bolt.session(&mut self.batteries).enable_notifications()
        {
            print_error(&e);
        }

        self.devices
            .iter_mut()
            .for_each(|(dev, slot)| refresh_slot(&mut self.bolt, &mut self.batteries, dev, slot, &self.settings));
    }

    /// Handle events as they come and refresh every `interval`, until the
    /// receiver goes away.
    pub fn run(&mut self, interval: Duration) -> Result<Infallible, MonitorError> {
        let mut next_refresh = Instant::now() + interval;

        loop {
            if let Some(event) = self.bolt.session(&mut self.batteries).next_event(next_refresh)? {
                self.handle_event(event);
            }

            // Also while events keep coming.
            if Instant::now() >= next_refresh {
                self.refresh_all();

                next_refresh = Instant::now() + interval;
            }
        }
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::LinkUp { dev, wireless_pid } => self.handle_link_up(dev, wireless_pid),
            Event::LinkDown { dev } => {
                if self.settings.verbose {
                    eprintln!("device {dev}: link down");
                }
            }
            Event::Unpaired { dev } => self.forget(dev, "was unpaired"),
            Event::Feature { dev, feature_index, params } => {
                if let Some(tracked) = &mut self.devices[dev]
                    && tracked.feature.index().get() == feature_index
                    && let Some(reading) = tracked.feature.parse_event(&params)
                {
                    publish_logged(&mut self.batteries.0[dev], dev, tracked, reading, &self.settings);
                }
            }
        }
    }

    /// A device (re)connected: discover it if needed and read its battery.
    fn handle_link_up(&mut self, dev: DeviceIndex, wireless_pid: u16) {
        if self.settings.verbose {
            eprintln!("device {dev}: link up");
        }

        let replaced = self.devices[dev]
            .as_ref()
            .and_then(|tracked| tracked.wireless_pid)
            .is_some_and(|known| known != wireless_pid);

        if replaced {
            self.forget(dev, "was replaced by another device");
        }

        refresh_slot(&mut self.bolt, &mut self.batteries, dev, &mut self.devices[dev], &self.settings);

        if let Some(tracked) = &mut self.devices[dev] {
            tracked.wireless_pid = Some(wireless_pid);
        }
    }

    /// Stop tracking the device in this slot and remove its virtual battery.
    fn forget(&mut self, dev: DeviceIndex, why: &str) {
        if let Some(tracked) = self.devices[dev].take() {
            println!("{} (device {dev}) {why}", tracked.display_name(dev));
        }

        self.batteries.0[dev] = None;
    }
}

/// Discover the device in `slot` if it is not tracked yet, then read and
/// publish its battery.
fn refresh_slot(
    bolt: &mut Bolt,
    batteries: &mut Batteries,
    dev: DeviceIndex,
    slot: &mut Option<Tracked>,
    settings: &Settings,
) {
    if slot.is_none() {
        *slot = discover_logged(&mut bolt.session(batteries), dev, settings);
    }

    let Some(tracked) = slot else {
        return;
    };

    // The name could not be read when the device was discovered.
    if tracked.name.is_none()
        && let Some(name) = read_name(&mut bolt.session(batteries), dev, settings)
    {
        tracked.name = Some(name);
        tracked.last = None;

        // Recreated with the name on the next publish.
        batteries.0[dev] = None;
    }

    if let Some(reading) = poll(&mut bolt.session(batteries), dev, tracked, settings) {
        publish_logged(&mut batteries.0[dev], dev, tracked, reading, settings);
    }
}

/// Battery feature, name, kind and unit id of device `dev`; `Ok(None)` if it
/// has no battery feature. Only the battery feature is required.
fn discover<B: Background>(
    session: &mut Session<'_, B>,
    dev: DeviceIndex,
    settings: &Settings,
) -> Result<Option<Tracked>, DiscoverError> {
    let Some(feature) = session.find_battery(dev).map_err(|source| DiscoverError::Battery { dev, source })? else {
        return Ok(None);
    };

    let name = read_name(session, dev, settings);

    let kind = session.device_kind(dev).unwrap_or_else(|source| {
        settings.debug(&IdentifyError::Kind { dev, source });
        None
    });

    let unit_id = session.unit_id(dev).unwrap_or_else(|source| {
        settings.debug(&IdentifyError::UnitId { dev, source });
        None
    });

    Ok(Some(Tracked { feature, name, kind, unit_id, wireless_pid: None, last: None }))
}

fn discover_logged<B: Background>(
    session: &mut Session<'_, B>,
    dev: DeviceIndex,
    settings: &Settings,
) -> Option<Tracked> {
    // Empty slots and sleeping devices end up here too, so only when verbose.
    let tracked = discover(session, dev, settings).unwrap_or_else(|e| {
        settings.debug(&e);
        None
    })?;

    let kind = tracked.kind.map_or(Cow::Borrowed("device"), |kind| Cow::Owned(format!("{kind:?}")));
    let unit_id = tracked.unit_id.map_or(Cow::Borrowed("unknown"), |id| Cow::Owned(id.to_string()));

    println!("found {} on device {dev}: {kind}, {}, unit id {unit_id}", tracked.display_name(dev), tracked.feature);

    Some(tracked)
}

fn read_name<B: Background>(session: &mut Session<'_, B>, dev: DeviceIndex, settings: &Settings) -> Option<Box<str>> {
    session.device_name(dev).unwrap_or_else(|source| {
        settings.debug(&IdentifyError::Name { dev, source });
        None
    })
}

/// Read the battery; `None` if that failed, usually because the device is
/// asleep. It sends an event when it wakes up.
fn poll<B: Background>(
    session: &mut Session<'_, B>,
    dev: DeviceIndex,
    tracked: &Tracked,
    settings: &Settings,
) -> Option<Reading> {
    session
        .read_battery(dev, tracked.feature)
        .map_err(|source| settings.debug(&PollBatteryError::Read { dev, source }))
        .ok()
}

/// Print the reading if it changed and send it to the virtual battery,
/// creating that first if needed.
fn publish_logged(
    battery: &mut Option<UhidBattery>,
    dev: DeviceIndex,
    tracked: &mut Tracked,
    reading: Reading,
    settings: &Settings,
) {
    // Devices that do not know their level while charging: keep the last one.
    let Some(percent) = reading.percent.or(tracked.last.and_then(|last| last.percent)) else {
        if settings.verbose {
            eprintln!("device {dev}: no battery level known yet ({reading})");
        }

        return;
    };

    let reading = Reading { percent: Some(percent), ..reading };

    if tracked.last != Some(reading) {
        println!("{} (device {dev}): {reading}", tracked.display_name(dev));
    }

    tracked.last = Some(reading);

    if settings.dry_run {
        return;
    }

    if let Err(e) = publish(battery, dev, tracked, percent, reading.state, settings) {
        print_error(&e);

        // Recreated on the next publish.
        if e.device_is_gone() {
            *battery = None;
        }
    }
}

fn publish(
    battery: &mut Option<UhidBattery>,
    dev: DeviceIndex,
    tracked: &Tracked,
    percent: Percent,
    state: ChargeState,
    settings: &Settings,
) -> Result<(), PublishError> {
    let uhid = match battery.as_mut() {
        Some(uhid) => uhid,
        None => {
            let uhid = UhidBattery::create(
                &tracked.display_name(dev),
                &tracked.uniq(dev, settings),
                LOGITECH_VENDOR,
                BOLT_PRODUCT,
                tracked.shape(),
            )
            .map_err(|source| PublishError::Create { dev, source })?;

            battery.insert(uhid)
        }
    };

    // hid-input only knows charging and discharging: Full reads as the latter.
    uhid.report(percent, state == ChargeState::Charging).map_err(|source| PublishError::Report { dev, source })
}
