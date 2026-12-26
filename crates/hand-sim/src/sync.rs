//! The sync with a computer, over a port of this PC in place of the cable, for
//! the real `handsync`.

use crate::flash::Flash;
use embedded_io_adapters::tokio_1::FromTokio;
use hand_system::sync::{Memory, Session, Shared};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Runtime};

/// The task that is one of its own on the device. Here it goes on whenever
/// the simulator has nothing else to do.
pub struct Dock {
    at: SocketAddr,
    shared: &'static Shared<'static, Flash>,
    runtime: Runtime,
    task: Pin<Box<dyn Future<Output = ()>>>,
}

impl Dock {
    /// Listens on this port of the PC, or for 0 on any that is free. Nobody
    /// else in the network can reach it.
    ///
    /// # Errors
    /// If the PC does not give the port away.
    pub fn new(port: u16, mut session: Session<'static, Flash>) -> io::Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let net = runtime.block_on(TcpListener::bind((Ipv4Addr::LOCALHOST, port)))?;
        let (at, shared) = (net.local_addr()?, session.shared());
        let task = Box::pin(async move {
            let mut memory = Box::new(Memory::NEW);
            // Whoever comes meanwhile waits for the end of this one.
            loop {
                let Ok((line, _)) = net.accept().await else { continue };
                _ = line.set_nodelay(true);
                _ = session.serve(FromTokio::new(line), &mut memory).await;
            }
        });
        Ok(Self { at, shared, runtime, task })
    }

    /// What `handsync pair` wants to know.
    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.at
    }

    /// Lets the task work. True if there is something new to see.
    pub fn carry(&mut self) -> bool {
        let task = &mut self.task;
        self.runtime.block_on(async { _ = tokio::time::timeout(Duration::from_millis(1), task).await });
        self.shared.take_news()
    }
}
