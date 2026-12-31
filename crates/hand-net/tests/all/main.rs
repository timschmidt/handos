//! Everything runs against servers on 127.0.0.1 that the tests start, with
//! certificates made for the one test.

mod card;
mod flash;
mod hostile;
mod http;
mod maps;
#[cfg(feature = "tls")]
mod memory;
mod net;
mod pick;
mod portal;
#[cfg(feature = "tls")]
mod public;
#[cfg(feature = "tls")]
mod quantum;
mod sntp;
#[cfg(feature = "tls")]
mod tls;
mod update;
mod wifi;
