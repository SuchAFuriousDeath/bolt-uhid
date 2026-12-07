//! Talking to the receiver: sending requests, matching their answers, and
//! collecting everything else as events.

use super::calls::Call;
use super::message::{Event, Hidpp10Code, Hidpp20Code, Message};
use super::raw::{
    DeviceIndex, DeviceShortBody, DeviceShortReport, FunctionSw, LongReport, LongReportId,
    NOTIFY_WIRELESS_SOFTWARE_PRESENT, Params, ReceiverBody, ReceiverIndex, ReceiverReport, Register, RegisterAccess,
    RegisterRequest, ShortReportId,
};
use crate::wait::{Background, PollError, wait_readable};
use rustix::io::Errno;
use std::collections::VecDeque;
use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::iter::Cycle;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use thiserror::Error;
use zerocopy::{Immutable, IntoBytes, TryFromBytes};

/// How long to wait for an answer before trying once more.
const RESPONSE_TIMEOUT: Duration = Duration::from_millis(1500);

/// Feature index of the Root feature on every HID++ 2.0 device.
pub const ROOT_INDEX: u8 = 0;

/// Who is talking to the receiver. Each role uses its own software ids, so a
/// dry run next to the daemon never takes the daemon's answers. Id 0 marks
/// device events; other programs (e.g. Solaar) pick their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Daemon,
    DryRun,
}

impl Role {
    const fn software_ids(self) -> RangeInclusive<u8> {
        match self {
            Self::Daemon => 0x2..=0x8,
            Self::DryRun => 0x9..=0xf,
        }
    }
}

#[derive(Debug, Error)]
pub enum OpenError {
    #[error("cannot open {path}")]
    Open {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, Error)]
pub enum LockError {
    #[error("another bolt-uhid is already serving this receiver")]
    AlreadyLocked,
    #[error("cannot lock the receiver")]
    Lock(#[source] io::Error),
}

#[derive(Debug, Error)]
pub enum SendError {
    #[error("cannot send a report to the receiver")]
    Write(#[source] io::Error),
}

#[derive(Debug, Error)]
pub enum ReadError {
    #[error(transparent)]
    Poll(#[from] PollError),
    #[error("cannot read from the receiver")]
    Read(#[source] io::Error),
}

impl ReadError {
    /// The receiver was unplugged: reads fail with ENODEV or EIO then.
    pub fn is_unplugged(&self) -> bool {
        match self {
            Self::Read(e) => matches!(Errno::from_io_error(e), Some(Errno::NODEV | Errno::IO)),
            Self::Poll(_) => false,
        }
    }
}

/// Why no answer arrived.
#[derive(Debug, Error)]
enum WaitReplyError {
    #[error("no answer")]
    NoAnswer,
    #[error(transparent)]
    Read(#[from] ReadError),
}

/// How a device or the receiver turned a request down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// From the receiver, e.g. when the slot is empty or the device is asleep.
    Hidpp10(Hidpp10Code),
    /// From the device itself.
    Hidpp20(Hidpp20Code),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hidpp10(code) => code.fmt(f),
            Self::Hidpp20(code) => code.fmt(f),
        }
    }
}

#[derive(Debug, Error)]
pub enum CallError {
    #[error(transparent)]
    Send(#[from] SendError),
    #[error("no answer (asleep?)")]
    NoAnswer,
    #[error("refused with {0}")]
    Refused(Refusal),
    #[error("malformed answer")]
    Malformed,
    #[error(transparent)]
    Read(#[from] ReadError),
}

#[derive(Debug, Error)]
pub enum RegisterError {
    #[error(transparent)]
    Send(#[from] SendError),
    #[error("no answer from the receiver")]
    NoAnswer,
    #[error("refused with {0}")]
    Refused(Hidpp10Code),
    #[error(transparent)]
    Read(#[from] ReadError),
}

#[derive(Debug, Error)]
pub enum EnableNotificationsError {
    #[error("cannot read the receiver's notification register")]
    Get(#[source] RegisterError),
    #[error("cannot write the receiver's notification register")]
    Set(#[source] RegisterError),
}

/// The receiver's HID++ hidraw node.
pub struct Bolt {
    file: File,
    /// Messages that arrived while waiting for an answer.
    pending: VecDeque<Message>,
    software_ids: Cycle<RangeInclusive<u8>>,
}

impl Bolt {
    pub fn open(path: &Path, role: Role) -> Result<Self, OpenError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|source| OpenError::Open { path: path.into(), source })?;

        Ok(Self { file, pending: VecDeque::new(), software_ids: role.software_ids().cycle() })
    }

    /// Take an exclusive advisory lock (flock) on the receiver node, so only
    /// one instance serves it. The kernel drops it when `Bolt` is dropped or
    /// the process dies, so there is nothing stale to clean up.
    pub fn lock(&self) -> Result<(), LockError> {
        self.file.try_lock().map_err(|e| match e {
            TryLockError::WouldBlock => LockError::AlreadyLocked,
            TryLockError::Error(source) => LockError::Lock(source),
        })
    }

    /// Talk to the receiver while keeping `background` served.
    pub fn session<'a, B: Background>(&'a mut self, background: &'a mut B) -> Session<'a, B> {
        Session { bolt: self, background }
    }

    fn next_software_id(&mut self) -> u8 {
        self.software_ids.next().expect("cycling over a non-empty range never ends")
    }
}

/// The receiver plus whatever must keep being served while we wait for it.
pub struct Session<'a, B> {
    bolt: &'a mut Bolt,
    background: &'a mut B,
}

impl<B: Background> Session<'_, B> {
    /// The next event, waiting until `deadline` at most; `Ok(None)` if none came.
    pub fn next_event(&mut self, deadline: Instant) -> Result<Option<Event>, ReadError> {
        while let Some(message) = self.next_message(deadline)? {
            if let Some(event) = Event::from_message(message) {
                return Ok(Some(event));
            }
        }

        Ok(None)
    }

    /// Make sure the receiver sends device connection notifications (sub id
    /// 0x41). Without the DJ driver nobody else turns them on, and a receiver
    /// that lost power without being re-enumerated forgets them. Other flags,
    /// e.g. set by Solaar, are kept.
    pub fn enable_notifications(&mut self) -> Result<(), EnableNotificationsError> {
        let current = self
            .register(RegisterAccess::GetShort, Register::Notifications, [0; 3])
            .map_err(EnableNotificationsError::Get)?;

        let mut wanted = current;

        wanted.iter_mut().zip(NOTIFY_WIRELESS_SOFTWARE_PRESENT).for_each(|(w, bit)| *w |= bit);

        if wanted == current {
            return Ok(());
        }

        self.register(RegisterAccess::SetShort, Register::Notifications, wanted)
            .map(drop)
            .map_err(EnableNotificationsError::Set)
    }

    /// Call a HID++ 2.0 function and wait for its reply, trying once more if
    /// no answer arrives (a stalled SET_REPORT can be lost). Every attempt
    /// uses a fresh software id, so a late answer to an earlier attempt or
    /// request is not mistaken for this one.
    pub fn call<C: Call>(&mut self, dev: DeviceIndex, feature_index: u8, call: &C) -> Result<C::Reply, CallError> {
        const { assert!(size_of::<C::Reply>() == size_of::<Params>(), "a reply is a whole parameter block") };

        let params = match self.call_once(dev, feature_index, call) {
            Err(CallError::NoAnswer) => self.call_once(dev, feature_index, call),
            other => other,
        }?;

        C::Reply::try_read_from_bytes(&params).map_err(|_| CallError::Malformed)
    }

    fn call_once<C: Call>(&mut self, dev: DeviceIndex, feature_index: u8, call: &C) -> Result<Params, CallError> {
        let function_sw = FunctionSw::new(C::FUNCTION, self.bolt.next_software_id());

        self.send(&LongReport {
            report_id: LongReportId::Long,
            device: dev,
            feature_index,
            function_sw,
            params: call.params(),
        })?;

        match self.wait_reply(|message| match_call_reply(message, dev, feature_index, function_sw)) {
            Ok(reply) => reply.map_err(CallError::Refused),
            Err(WaitReplyError::NoAnswer) => Err(CallError::NoAnswer),
            Err(WaitReplyError::Read(e)) => Err(CallError::Read(e)),
        }
    }

    /// Read or write a receiver register (HID++ 1.0), trying once more if no
    /// answer arrives; returns the value in the reply.
    fn register(
        &mut self,
        access: RegisterAccess,
        register: Register,
        value: [u8; 3],
    ) -> Result<[u8; 3], RegisterError> {
        match self.register_once(access, register, value) {
            Err(RegisterError::NoAnswer) => self.register_once(access, register, value),
            other => other,
        }
    }

    fn register_once(
        &mut self,
        access: RegisterAccess,
        register: Register,
        value: [u8; 3],
    ) -> Result<[u8; 3], RegisterError> {
        self.send(&RegisterRequest {
            report_id: ShortReportId::Short,
            device: ReceiverIndex::Receiver,
            access,
            register,
            value,
        })?;

        match self.wait_reply(|message| match_register_reply(message, access, register)) {
            Ok(reply) => reply.map_err(RegisterError::Refused),
            Err(WaitReplyError::NoAnswer) => Err(RegisterError::NoAnswer),
            Err(WaitReplyError::Read(e)) => Err(RegisterError::Read(e)),
        }
    }

    /// Write one report. The Bolt receiver has no interrupt-OUT endpoint, so
    /// hidraw sends it as SET_REPORT; the receiver sometimes stalls that
    /// (EPIPE) but still acts on it, so treat that as sent.
    fn send<R: IntoBytes + Immutable>(&mut self, report: &R) -> Result<(), SendError> {
        match self.bolt.file.write_all(report.as_bytes()) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            other => other.map_err(SendError::Write),
        }
    }

    /// Wait up to [`RESPONSE_TIMEOUT`] for the first message `classify`
    /// recognizes as the reply; everything else is kept for
    /// [`Self::next_event`].
    fn wait_reply<T>(&mut self, mut classify: impl FnMut(&Message) -> Option<T>) -> Result<T, WaitReplyError> {
        let deadline = Instant::now() + RESPONSE_TIMEOUT;

        loop {
            let message = self.read_message(deadline)?.ok_or(WaitReplyError::NoAnswer)?;

            match classify(&message) {
                Some(reply) => return Ok(reply),
                None => self.bolt.pending.push_back(message),
            }
        }
    }

    /// A message kept while waiting for an answer, or else a new one.
    fn next_message(&mut self, deadline: Instant) -> Result<Option<Message>, ReadError> {
        match self.bolt.pending.pop_front() {
            Some(message) => Ok(Some(message)),
            None => self.read_message(deadline),
        }
    }

    /// The next HID++ message from the receiver, waiting until `deadline` at
    /// most; `Ok(None)` if none came. Reports that are not HID++ traffic we
    /// understand are skipped.
    fn read_message(&mut self, deadline: Instant) -> Result<Option<Message>, ReadError> {
        let mut buf = [0u8; 64];

        while wait_readable(&self.bolt.file, deadline, self.background)? {
            let n = self.bolt.file.read(&mut buf).map_err(ReadError::Read)?;

            if let Some(message) = buf.get(..n).and_then(Message::parse) {
                return Ok(Some(message));
            }
        }

        Ok(None)
    }
}

/// Whether `message` answers the HID++ 2.0 call sent to `dev` with this
/// feature index and function/software id: its parameters, or how it was
/// refused.
fn match_call_reply(
    message: &Message,
    dev: DeviceIndex,
    feature_index: u8,
    function_sw: FunctionSw,
) -> Option<Result<Params, Refusal>> {
    match *message {
        Message::Long(r) if r.device == dev && r.feature_index == feature_index && r.function_sw == function_sw => {
            Some(Ok(r.params))
        }
        Message::Hidpp20Error(e)
            if e.device == dev && e.feature_index == feature_index && e.function_sw == function_sw =>
        {
            Some(Err(Refusal::Hidpp20(Hidpp20Code(e.code))))
        }
        // From the receiver, e.g. when the slot is empty.
        Message::Device(DeviceShortReport { device, body: DeviceShortBody::Error(e), .. })
            if device == dev && e.request_sub_id == feature_index && e.request_address == function_sw.0 =>
        {
            Some(Err(Refusal::Hidpp10(Hidpp10Code(e.code))))
        }
        _ => None,
    }
}

/// Whether `message` answers the register access: the value, or the error.
fn match_register_reply(
    message: &Message,
    access: RegisterAccess,
    register: Register,
) -> Option<Result<[u8; 3], Hidpp10Code>> {
    let Message::Receiver(ReceiverReport { body, .. }) = *message else {
        return None;
    };

    match (access, body) {
        (RegisterAccess::SetShort, ReceiverBody::SetRegister(r))
        | (RegisterAccess::GetShort, ReceiverBody::GetRegister(r))
            if r.register == register =>
        {
            Some(Ok(r.value))
        }
        (_, ReceiverBody::Error(e)) if e.request_sub_id == access as u8 && e.request_address == register as u8 => {
            Some(Err(Hidpp10Code(e.code)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(bytes: &[u8]) -> Message {
        Message::parse(bytes).expect("test report parses")
    }

    fn long(device: u8, feature_index: u8, function_sw: u8, first: u8) -> Message {
        let mut bytes = [0u8; 20];

        bytes[..5].copy_from_slice(&[0x11, device, feature_index, function_sw, first]);

        parse(&bytes)
    }

    #[test]
    fn call_reply_needs_matching_software_id() {
        let sw = FunctionSw(0x1b);

        assert_eq!(
            match_call_reply(&long(1, 8, 0x1b, 0x5f), DeviceIndex::One, 8, sw).map(|r| r.map(|p| p[0])),
            Some(Ok(0x5f))
        );
        assert_eq!(match_call_reply(&long(1, 8, 0x1c, 0x5f), DeviceIndex::One, 8, sw), None);
        assert_eq!(match_call_reply(&long(2, 8, 0x1b, 0x5f), DeviceIndex::One, 8, sw), None);
        assert_eq!(match_call_reply(&long(1, 9, 0x1b, 0x5f), DeviceIndex::One, 8, sw), None);
    }

    #[test]
    fn call_refusals() {
        let sw = FunctionSw(0x0b);

        let hidpp20 = long(1, 0xff, 8, 0x0b);
        let hidpp20 = match hidpp20 {
            Message::Hidpp20Error(_) => hidpp20,
            other => panic!("expected a HID++ 2.0 error, got {other:?}"),
        };

        assert_eq!(match_call_reply(&hidpp20, DeviceIndex::One, 8, sw), Some(Err(Refusal::Hidpp20(Hidpp20Code(0)))));

        let empty_slot = parse(&[0x10, 0x02, 0x8f, 0x00, 0x0b, 0x09, 0x00]);

        assert_eq!(
            match_call_reply(&empty_slot, DeviceIndex::Two, 0, sw),
            Some(Err(Refusal::Hidpp10(Hidpp10Code(0x09))))
        );
        assert_eq!(match_call_reply(&empty_slot, DeviceIndex::Two, 0, FunctionSw(0x0c)), None);
    }

    #[test]
    fn register_replies() {
        let get = parse(&[0x10, 0xff, 0x81, 0x00, 0x00, 0x09, 0x00]);
        let set = parse(&[0x10, 0xff, 0x80, 0x00, 0x00, 0x00, 0x00]);
        let refused = parse(&[0x10, 0xff, 0x8f, 0x80, 0x00, 0x03, 0x00]);

        assert_eq!(match_register_reply(&get, RegisterAccess::GetShort, Register::Notifications), Some(Ok([0, 9, 0])));
        assert_eq!(match_register_reply(&get, RegisterAccess::SetShort, Register::Notifications), None);
        assert_eq!(match_register_reply(&set, RegisterAccess::SetShort, Register::Notifications), Some(Ok([0; 3])));
        assert_eq!(
            match_register_reply(&refused, RegisterAccess::SetShort, Register::Notifications),
            Some(Err(Hidpp10Code(0x03)))
        );
    }
}
