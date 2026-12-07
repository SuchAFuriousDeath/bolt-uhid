//! Waiting for file descriptors with poll(2), while serving others.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::io;
use std::iter;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};
use thiserror::Error;

/// File descriptors that must keep being served while we wait for another one,
/// e.g. virtual devices whose kernel requests time out otherwise.
pub trait Background {
    /// The descriptors to watch, in a stable order.
    fn fds(&self) -> Vec<BorrowedFd<'_>>;

    /// Called after every wakeup with the readiness of [`Self::fds`], in the
    /// same order.
    fn serve(&mut self, ready: &[bool]);
}

#[derive(Debug, Error)]
pub enum PollError {
    #[error("cannot wait for file descriptors")]
    Poll(#[source] io::Error),
}

/// Wait until `fd` is readable (`true`) or `deadline` passes (`false`), serving
/// `background` in the meantime. Signals do not cut the wait short.
pub fn wait_readable<F: AsFd, B: Background>(fd: &F, deadline: Instant, background: &mut B) -> Result<bool, PollError> {
    loop {
        let timeout = deadline.saturating_duration_since(Instant::now());
        let (fd_ready, background_ready) = poll_once(fd, background, timeout)?;

        background.serve(&background_ready);

        if fd_ready {
            return Ok(true);
        }

        if Instant::now() >= deadline {
            return Ok(false);
        }
    }
}

/// One poll(2) over `fd` and the background descriptors; returns which are
/// ready. A signal counts as nothing being ready.
fn poll_once<F: AsFd, B: Background>(
    fd: &F,
    background: &B,
    timeout: Duration,
) -> Result<(bool, Vec<bool>), PollError> {
    let background_fds = background.fds();

    let mut fds = Vec::from_iter(
        iter::once(PollFd::new(fd, PollFlags::IN))
            .chain(background_fds.iter().map(|fd| PollFd::new(fd, PollFlags::IN))),
    );

    match poll(&mut fds, Some(&timespec(timeout))) {
        Ok(_) | Err(Errno::INTR) => {}
        Err(errno) => return Err(PollError::Poll(errno.into())),
    }

    let fd_ready = fds.first().is_some_and(is_ready);
    let background_ready = Vec::from_iter(fds.iter().skip(1).map(is_ready));

    Ok((fd_ready, background_ready))
}

/// Readable, or something happened that a read will report (hangup, error).
fn is_ready(fd: &PollFd<'_>) -> bool {
    fd.revents().intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR)
}

fn timespec(duration: Duration) -> Timespec {
    // Only unrepresentable for absurd durations: wait "forever" then.
    Timespec::try_from(duration).unwrap_or(Timespec { tv_sec: i64::MAX, tv_nsec: 0 })
}
