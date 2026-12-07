//! bolt-uhid: expose the batteries of devices paired to a Logitech Bolt
//! receiver as ordinary power_supply devices, without any kernel module.
//!
//! Reads battery levels over HID++ from the receiver's hidraw node (the same
//! way Solaar / Logi Options+ do) and feeds each one into a virtual HID device
//! created through /dev/uhid; hid-input then registers a power_supply that
//! UPower and desktops pick up.

mod errors;
mod hidpp;
mod monitor;
mod percent;
mod uhid;
mod wait;

use clap::Parser;
use hidpp::{Bolt, FindHidrawError, LockError, OpenError, Role};
use monitor::{Monitor, MonitorError, Settings};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use thiserror::Error;

/// Expose the batteries of Logitech Bolt devices as power_supply devices via uhid.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Options {
    /// Read every battery once, print it and exit; create no uhid devices.
    /// Needs no root if you may access the receiver's hidraw node.
    #[arg(long)]
    dry_run: bool,

    /// Print diagnostics (device errors, link changes).
    #[arg(short, long)]
    verbose: bool,

    /// Seconds between battery polls (events are handled immediately).
    #[arg(long, default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..=86_400), conflicts_with = "dry_run")]
    interval: u64,

    /// Receiver hidraw node to serve (default: the first Bolt receiver found).
    /// Nodes that are not a Bolt receiver's HID++ interface are skipped.
    #[arg(long)]
    hidraw: Option<PathBuf>,
}

#[derive(Debug, Error)]
enum RunError {
    #[error(transparent)]
    FindReceiver(#[from] FindHidrawError),
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error(transparent)]
    Lock(#[from] LockError),
    #[error(transparent)]
    Monitor(#[from] MonitorError),
}

fn main() -> ExitCode {
    let opts = Options::parse();

    match run(&opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            errors::print_error(&e);

            ExitCode::FAILURE
        }
    }
}

fn run(opts: &Options) -> Result<(), RunError> {
    let path = match opts.hidraw.as_deref() {
        Some(path) if !hidpp::is_bolt_hidraw(path) => {
            eprintln!("{} is not a Bolt receiver's HID++ interface, nothing to do", path.display());

            return Ok(());
        }
        Some(path) => path.to_owned(),
        None => hidpp::find_bolt_hidraw()?,
    };

    let role = if opts.dry_run { Role::DryRun } else { Role::Daemon };
    let bolt = Bolt::open(&path, role)?;

    // A dry run only reads, so it may run next to the daemon.
    if !opts.dry_run {
        bolt.lock()?;
    }

    if opts.verbose {
        eprintln!("using {}", path.display());
    }

    let receiver: Box<str> =
        path.file_name().map_or_else(|| path.display().to_string().into(), |name| name.to_string_lossy().into());
    let mut monitor = Monitor::new(bolt, Settings { dry_run: opts.dry_run, verbose: opts.verbose, receiver });

    monitor.refresh_all();

    if opts.dry_run {
        return Ok(());
    }

    match monitor.run(Duration::from_secs(opts.interval)) {
        // systemd stops us anyway (BindsTo= the node); not a failure.
        Err(e) if e.receiver_unplugged() => {
            eprintln!("the receiver was unplugged");

            Ok(())
        }
        Err(e) => Err(e.into()),
        Ok(never) => match never {},
    }
}
