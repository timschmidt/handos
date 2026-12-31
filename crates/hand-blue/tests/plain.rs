//! What the host stack does with a hostile peer when nothing stands between
//! them: the reason for the filter.

mod air;
mod made;

use air::{Air, Radio, Who};
use bt_hci::controller::ExternalController;
use embassy_futures::block_on;
use embassy_futures::select::select;
use embassy_futures::yield_now;
use embassy_time::{Duration, with_timeout};
use rand_chacha::rand_core::SeedableRng;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use trouble_host::prelude::*;

const ATT: u16 = 4;

/// Connects the plain host to a peer that says all of `words` as soon as it is
/// connected, before any pairing. Where the host fell over, if it did.
fn falls(words: &[(u16, Vec<u8>)]) -> Option<String> {
    let air = Air::new(7);
    let run = async {
        let mut room: HostResources<DefaultPacketPool, 1, 1> = HostResources::new();
        let controller: ExternalController<_, 2> = ExternalController::new(Radio(&air, Who::Central));
        let stack = trouble_host::new(controller, &mut room).build();
        let mut runner = stack.runner();
        let mut central = stack.central();
        let peer = [Address::random([2, 0, 0, 0, 0, 0xc0])];
        let work = async {
            let config = ConnectConfig {
                scan_config: ScanConfig { filter_accept_list: &peer, ..ScanConfig::default() },
                connect_params: RequestedConnParams::default(),
            };
            let c = central.connect(&config).await.unwrap();
            for (channel, data) in words {
                air.say(*channel, data);
                // The host has its turn, and nobody takes what it reports.
                yield_now().await;
                while with_timeout(Duration::from_micros(50), c.next()).await.is_ok() {}
            }
        };
        air.tell(&[2, 1, 6]);
        // It may end the connection, or itself: only a panic is a fall.
        select(runner.run(), work).await;
    };
    static WHERE: Mutex<Option<String>> = Mutex::new(None);
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|i| {
        let at = i.location().map_or(String::new(), |l| {
            format!("{}:{}", l.file().rsplit_once("/src/").map_or(l.file(), |f| f.1), l.line())
        });
        let why = i.payload().downcast_ref::<String>().cloned();
        let why = why.or_else(|| i.payload().downcast_ref::<&str>().map(|s| (*s).into()));
        *WHERE.lock().unwrap() = Some(format!("{at}: {}", why.unwrap_or_default()));
    }));
    let done = catch_unwind(AssertUnwindSafe(|| block_on(run)));
    std::panic::set_hook(quiet);
    done.err().and_then(|_| WHERE.lock().unwrap().take())
}

/// If this fails after an update of `trouble-host`, it was mended there. The
/// filter stays all the same. One test, as the panic hook is everybody's.
#[test]
fn an_empty_packet_takes_the_plain_host_down() {
    let att = |b: &[u8]| falls(&[(ATT, b.to_vec())]);
    assert_eq!(att(&[0xff]), None, "what it does not know it answers");
    assert_eq!(att(&[0x1b, 3, 0, 1]), None, "a message for a place that nobody asked about");
    let why = att(&[]).expect("an empty one");
    assert!(why.starts_with("host.rs:") && why.contains("the len is 0"), "{why}");
}

/// Looks for more of that kind: `cargo test -p hand-blue --test host --
/// --ignored --nocapture`.
#[test]
#[ignore = "it looks for faults of others, and has no opinion"]
fn whatever_else_takes_it_down() {
    let mut dice = 0x9e37_79b9_7f4a_7c15u64;
    let mut roll = |n: usize| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        (dice >> 8) as usize % n
    };
    let mut found = BTreeMap::<String, (usize, Vec<(u16, Vec<u8>)>)>::new();
    for _ in 0..20_000 {
        let words: Vec<_> = (0..1 + roll(4))
            .map(|_| {
                let channel = [4, 5, 6][roll(3)];
                let mut data: Vec<u8> = (0..1 + roll(24)).map(|_| roll(256) as u8).collect();
                // The first byte says what it is.
                data[0] = roll(if channel == 4 { 0x24 } else { 0x19 }) as u8;
                if channel == 5 && data.len() >= 4 && roll(4) != 0 {
                    let len = data.len() as u16 - 4;
                    data[2..4].copy_from_slice(&len.to_le_bytes());
                }
                (channel, data)
            })
            .collect();
        if let Some(why) = falls(&words) {
            found.entry(why).or_insert_with(|| (0, words)).0 += 1;
        }
    }
    println!("{found:#02x?}");
}

/// Another fault of it, that does not concern us, as we have no such address:
/// what it makes from a key is not known by that key. The sample of the
/// specification is, so the maker is wrong. This fails once it is mended.
#[test]
fn its_private_addresses_cannot_be_resolved() {
    let irk = IdentityResolvingKey::from_le_bytes(made::IRK).unwrap();
    assert!(irk.resolve_address(&BdAddr::new(made::TODAY.bytes)));
    assert!(irk.resolve_address(&BdAddr::new(made::TOMORROW.bytes)));
    let mut dice = rand_chacha::ChaCha12Rng::from_seed([7; 32]);
    let known = (0..100).filter(|_| irk.resolve_address(&BdAddr::new(irk.generate_resolvable_address(&mut dice))));
    assert!(known.count() < 5);
}
