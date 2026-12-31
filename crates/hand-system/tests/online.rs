//! Several tasks wait for a network, on the network stack of the firmware.

mod cable;

use cable::{Tasks, cable};
use embassy_net::{Config, ConfigV4, Ipv4Address, Ipv4Cidr, StackResources, StaticConfigV4};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use hand_system::online::Online;
use std::cell::{Cell, RefCell};

fn address() -> ConfigV4 {
    let address = Ipv4Cidr::new(Ipv4Address::new(192, 0, 2, 1), 24);
    ConfigV4::Static(StaticConfigV4 { address, gateway: None, dns_servers: Default::default() })
}

/// Without a network everybody who wants one sleeps. In the firmware they
/// once woke each other all the time, from the moment that Wi-Fi was lost.
#[test]
fn those_who_wait_for_a_network_let_the_processor_sleep() {
    let (near, _far) = cable();
    let mut resources = StackResources::<2>::new();
    let (stack, mut runner) = embassy_net::new(near, Config::default(), &mut resources, 1);
    let online = Online::<CriticalSectionRawMutex>::new();
    let (told, seen) = (RefCell::new(Vec::new()), Cell::new([0; 2]));
    let count = |i: usize| {
        let mut all = seen.get();
        all[i] += 1;
        seen.set(all);
    };
    let mut tasks = Tasks::default();
    tasks.add(async { runner.run().await });
    tasks.add(async { online.follow(stack, async |up| told.borrow_mut().push(up)).await });
    for i in 0..2 {
        let (online, count) = (&online, &count);
        tasks.add(async move {
            loop {
                online.until(true).await;
                count(i);
                online.until(false).await;
            }
        });
    }
    for round in 1..=3 {
        let polls = tasks.settle();
        assert!(polls < 50, "nobody has anything to do, and still {polls} times somebody was woken");
        assert!(!online.is_up());
        stack.set_config_v4(address());
        tasks.settle();
        assert!(online.is_up());
        assert_eq!(seen.get(), [round; 2]);
        stack.set_config_v4(ConfigV4::None);
    }
    tasks.settle();
    assert_eq!(*told.borrow(), [true, false, true, false, true, false]);
}
