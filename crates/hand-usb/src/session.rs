//! The drive from the first to the last.

use crate::PACKET;
use crate::bot::{Bot, Served};
use crate::control::{Control, Flow, Identity};
use crate::scsi::Unit;
use crate::watch::{End, Judge, Limits};
use core::cell::Cell;
use embassy_futures::join::join3;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_sync::signal::Signal;
use embassy_usb_driver::{Bus, Driver, Endpoint, EndpointConfig, EndpointError, EndpointInterval, EndpointType};
use hand_fs::{BlockDevice, Sector};

/// How far it is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Progress {
    /// A computer uses the drive now.
    pub is_used: bool,
    pub is_ejected: bool,
    /// Between two commands.
    pub(crate) is_resting: bool,
    /// The one that has begun is the last.
    pub(crate) is_ending: bool,
    pub commands: u32,
    /// Bytes that went from the card to the computer, and the other way.
    pub read: u64,
    pub written: u64,
    /// Commands that the card failed at, or that made no sense.
    pub errors: u32,
}

/// What there is beside the bus.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// In milliseconds, from anywhere.
    pub now: u64,
    /// The cable has power.
    pub has_power: bool,
    /// Somebody wants it to end.
    pub end: Option<End>,
}

/// The rest of the device.
#[allow(async_fn_in_trait)]
pub trait Outside {
    /// Waits a moment, a quarter of a second or so, and looks. It hears how far
    /// it is.
    async fn look(&mut self, p: &Progress) -> Look;
}

/// How it was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Summary {
    pub end: End,
    pub progress: Progress,
}

/// A command under way gets so long to come to its end, in milliseconds.
const PATIENCE: u64 = 1_500;

/// Gives the card to a computer until one of the two has had enough, or nobody
/// is there any more. Afterwards the computer does not see the device, all that
/// it has written is on the card, and the driver is gone.
///
/// `buf` is for the data: two halves, of at least a sector each.
pub async fn lend<'d, D: Driver<'d>, B: BlockDevice>(
    mut driver: D,
    card: B,
    unit: Unit,
    id: &Identity<'_>,
    limits: Limits,
    buf: &mut [Sector],
    outside: &mut impl Outside,
) -> Summary {
    let bulk = EndpointConfig::new(None, EndpointType::Bulk, PACKET, EndpointInterval::NONE);
    let (Ok(to_host), Ok(from_host)) = (driver.alloc_endpoint_in(&bulk), driver.alloc_endpoint_out(&bulk)) else {
        return Summary { end: End::Failed, progress: Progress::default() };
    };
    let ways = [to_host.info().addr, from_host.info().addr];
    let mut bus = driver.start(PACKET);
    bus.enable().await;

    let progress = Cell::new(Progress::default());
    let flow = Flow::new();
    let enough: Signal<NoopRawMutex, ()> = Signal::new();

    let requests = async {
        let answers = async {
            let mut control = Control::new(id, &flow, ways);
            loop {
                let e = bus.poll().await;
                control.event(&mut bus, e).await;
                progress.set(Progress { is_used: control.is_used(), ..progress.get() });
            }
        };
        match select(enough.wait(), answers).await {
            Either::First(()) => {}
            Either::Second(never) => never,
        }
        flow.end(&mut bus, ways).await;
        bus.disable().await;
    };
    let data = async {
        let mut bot = Bot::new(to_host, from_host, card, unit, buf, &progress);
        while flow.begin().await {
            bot.forget();
            loop {
                match bot.serve().await {
                    Ok(Served::Answered) => {}
                    Ok(Served::Nonsense) | Err(EndpointError::BufferOverflow) => {
                        flow.close();
                        bot.close().await;
                        break;
                    }
                    Ok(Served::Over) | Err(_) => break,
                }
            }
        }
        bot.sync().await;
    };
    let judging = async {
        let mut judge = Judge::new(limits);
        let (end, at) = loop {
            let p = progress.get();
            let look = outside.look(&p).await;
            let p = progress.get();
            let own = judge.step(look.now, look.has_power, p.is_used, p.is_ejected);
            if let Some(end) = look.end.or(own) {
                break (end, look.now);
            }
        };
        // Not in the middle of a command, if it can be helped.
        progress.set(Progress { is_ending: true, ..progress.get() });
        loop {
            let p = progress.get();
            if p.is_resting || !p.is_used || outside.look(&p).await.now.saturating_sub(at) > PATIENCE {
                break;
            }
        }
        enough.signal(());
        end
    };
    let (end, (), ()) = join3(judging, requests, data).await;
    Summary { end, progress: progress.get() }
}
