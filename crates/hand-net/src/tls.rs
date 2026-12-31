//! https: TLS 1.3 and 1.2 with rustls, which checks the server's certificate
//! against [`roots`]. There is no way to switch the check off.
//!
//! What is checked: the chain up to a known root, the signatures, that each
//! issuer may issue, name constraints, the purpose, the name or IP address,
//! and the dates. For the dates the clock must be set: without it, and with a
//! clock that is behind the date of the root list, nothing connects
//! ([`Error::ClockNotSet`]). Set it with [`crate::sntp`] first. Withdrawn
//! certificates are not recognised: that would need a request to the issuer
//! for each server, or lists of many megabytes.
//!
//! **Against quantum computers** the keys are agreed with X25519 and ML-KEM-768
//! together, where the server can do that; [`Session::resists_quantum`] tells.
//! The first message is some 1,480 bytes long because of it. A few old servers
//! break off when it comes in two pieces. That stays an error: nothing is
//! tried again without the protection. Whoever can cut a connection could
//! bring that about, and then read the recording one day.
//!
//! This module allocates: 7 KB once, and up to 18 KB while it connects.
//! A key of ML-KEM needs some 35 KB of stack, verifying a certificate some 30,
//! and both compute for a long time without a pause; run it in an executor that
//! nothing urgent shares. `README.md` has the numbers.

mod crypto;
pub mod roots;

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use embedded_io_async::{ErrorType, Read, Write};
use rustls::client::{Resumption, UnbufferedClientConnection};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::time_provider::TimeProvider;
use rustls::unbuffered::{ConnectionState, EncodeError, EncryptError, UnbufferedStatus};
use rustls::{CertificateError, ClientConfig, NamedGroup, RootCertStore};

use crate::{Certificate, Error};

/// The hardware's random numbers. It must refuse while its entropy is off.
pub trait Entropy: Send + Sync {
    fn fill(&self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom>;
}

/// The device's clock.
pub trait Clock: Send + Sync {
    /// Seconds since 1970, UTC; `None` as long as nobody has set it.
    fn unix(&self) -> Option<u64>;
}

/// The cryptography with its source of random numbers. Belongs in a `static`.
pub struct Crypto(crypto::Randomness);

impl Crypto {
    pub const fn new(random: &'static dyn Entropy) -> Self {
        Self(crypto::Randomness::new(random))
    }
}

struct Now(&'static dyn Clock);

impl fmt::Debug for Now {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Now")
    }
}

impl TimeProvider for Now {
    fn current_time(&self) -> Option<UnixTime> {
        // A clock behind this software was never set, whatever it says.
        let t = self.0.unix().filter(|t| *t >= roots::DATE)?;
        Some(UnixTime::since_unix_epoch(core::time::Duration::from_secs(t)))
    }
}

/// What all connections share. Make one and keep it.
#[derive(Clone)]
pub struct Tls {
    config: Arc<ClientConfig>,
    clock: &'static dyn Clock,
}

impl Tls {
    /// `own` are root certificates (DER) that the owner added, for a server of
    /// their own; they count like the built-in ones.
    pub fn new(crypto: &'static Crypto, clock: &'static dyn Clock, own: &[&[u8]]) -> Result<Self, Error> {
        let mut all = RootCertStore { roots: roots::ROOTS.to_vec() };
        for der in own {
            all.add(CertificateDer::from(*der)).map_err(|_| Error::Certificate(Certificate::Damaged))?;
        }
        let config = ClientConfig::builder_with_details(Arc::new(crypto.0.provider()), Arc::new(Now(clock)))
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .map_err(|_| Error::Tls)?;
        let mut config = config.with_root_certificates(all).with_no_client_auth();
        config.alpn_protocols = alloc::vec![b"http/1.1".to_vec()];
        // Remembered sessions would let servers recognise the device.
        config.resumption = Resumption::disabled();
        Ok(Self { config: Arc::new(config), clock })
    }

    /// Whether the clock allows to check a certificate.
    pub fn ready(&self) -> Result<(), Error> {
        Now(self.clock).current_time().map(|_| ()).ok_or(Error::ClockNotSet)
    }
}

/// The least room for what comes in: the longest record that TLS allows, and
/// the start of the next.
pub const INCOMING: usize = 18 * 1024;
/// Room for what goes out. Longer data is sent in several records.
pub const OUTGOING: usize = 2 * 1024;
/// What a record needs besides its contents.
const AROUND: usize = 64;

/// The buffers of a connection.
pub struct Room<'b> {
    pub incoming: &'b mut [u8],
    pub outgoing: &'b mut [u8],
}

enum Step {
    Again,
    /// More bytes must come before anything else can happen.
    Read,
    /// The handshake is done; data may go both ways.
    Ready,
    Closed,
}

/// What to do as soon as the connection allows it.
enum Wish<'d> {
    None,
    Send(&'d [u8]),
    Close,
}

/// One connection without its transport and buffers, which every call gets
/// anew: so the owner of all three is not tied up in lifetimes.
pub struct Session {
    conn: UnbufferedClientConnection,
    /// Bytes in `incoming`.
    filled: usize,
    /// Unpacked data that nobody has read yet, from `at` on.
    plain: Vec<u8>,
    at: usize,
    closed: bool,
}

fn reason(e: rustls::Error) -> Error {
    use CertificateError as C;
    match e {
        rustls::Error::InvalidCertificate(e) => Error::Certificate(match e {
            C::Expired | C::ExpiredContext { .. } => Certificate::Expired,
            C::NotValidYet | C::NotValidYetContext { .. } => Certificate::NotYetValid,
            C::NotValidForName | C::NotValidForNameContext { .. } => Certificate::WrongName,
            C::UnknownIssuer => Certificate::UnknownRoot,
            _ => Certificate::Damaged,
        }),
        rustls::Error::FailedToGetCurrentTime => Error::ClockNotSet,
        rustls::Error::FailedToGetRandomBytes => Error::NoRandom,
        _ => Error::Tls,
    }
}

impl Session {
    /// A connection to this server, before the first byte. [`shake`](Self::shake)
    /// comes next.
    #[inline(never)]
    pub fn begin(tls: &Tls, host: &str) -> Result<Self, Error> {
        tls.ready()?;
        let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        let name = ServerName::try_from(host).map_err(|_| Error::Address)?.to_owned();
        let conn = UnbufferedClientConnection::new(tls.config.clone(), name).map_err(reason)?;
        Ok(Self { conn, filled: 0, plain: Vec::new(), at: 0, closed: false })
    }

    /// The handshake. Succeeds only after the certificate was found good, and
    /// nothing may be sent before that.
    pub async fn shake(&mut self, io: &mut (impl Read + Write), room: &mut Room<'_>) -> Result<(), Error> {
        loop {
            match self.step(io, room, &mut Wish::None).await? {
                Step::Again => {}
                Step::Read => self.receive(io, room).await?,
                Step::Ready => return Ok(()),
                Step::Closed => return Err(Error::Cut),
            }
        }
    }

    /// Whether a recording of this connection stays closed to a quantum
    /// computer too. Who the server is was proven with the older signatures:
    /// they are only of use while the connection is made.
    pub fn resists_quantum(&self) -> bool {
        self.conn.negotiated_key_exchange_group().is_some_and(|g| g.name() == NamedGroup::X25519MLKEM768)
    }

    async fn receive(&mut self, io: &mut impl Read, room: &mut Room<'_>) -> Result<(), Error> {
        let free = room.incoming.get_mut(self.filled..).unwrap_or_default();
        if free.is_empty() {
            // A chain of certificates beyond all reason.
            return Err(Error::Tls);
        }
        match io.read(free).await {
            // Without a farewell somebody else may have cut the connection.
            Ok(0) | Err(_) => Err(Error::Cut),
            Ok(n) => {
                self.filled += n;
                Ok(())
            }
        }
    }

    /// One step of rustls. It must see all of `incoming` each time: it notes
    /// places in there.
    async fn step(&mut self, io: &mut impl Write, room: &mut Room<'_>, wish: &mut Wish<'_>) -> Result<Step, Error> {
        let UnbufferedStatus { discard, state } = self.conn.process_tls_records(&mut room.incoming[..self.filled]);
        let done = match state {
            Ok(ConnectionState::EncodeTlsData(mut e)) => match e.encode(room.outgoing) {
                Ok(n) => {
                    // rustls wants each piece of the handshake on its way
                    // before the next; they are few and short.
                    send(io, &room.outgoing[..n]).await.map(|()| Step::Again)
                }
                Err(EncodeError::InsufficientSize(_) | EncodeError::AlreadyEncoded) => Err(Error::Tls),
            },
            Ok(ConnectionState::TransmitTlsData(t)) => {
                t.done();
                Ok(Step::Again)
            }
            Ok(ConnectionState::ReadTraffic(mut r)) => {
                if self.at == self.plain.len() {
                    self.plain.clear();
                    self.at = 0;
                }
                loop {
                    match r.next_record() {
                        None => break Ok(Step::Again),
                        Some(Ok(record)) => self.plain.extend_from_slice(record.payload),
                        Some(Err(e)) => break Err(reason(e)),
                    }
                }
            }
            Ok(ConnectionState::BlockedHandshake) => Ok(Step::Read),
            Ok(ConnectionState::WriteTraffic(mut w)) => {
                let made = match core::mem::replace(wish, Wish::None) {
                    Wish::None => Ok(0),
                    Wish::Send(data) => w.encrypt(data, room.outgoing),
                    Wish::Close => w.queue_close_notify(room.outgoing),
                };
                match made {
                    Ok(0) => Ok(Step::Ready),
                    Ok(n) => send(io, &room.outgoing[..n]).await.map(|()| Step::Ready),
                    Err(EncryptError::InsufficientSize(_) | EncryptError::EncryptExhausted) => Err(Error::Tls),
                }
            }
            Ok(ConnectionState::PeerClosed | ConnectionState::Closed) => Ok(Step::Closed),
            Ok(_) => Err(Error::Tls),
            Err(e) => Err(reason(e)),
        };
        let discard = discard.min(self.filled);
        room.incoming.copy_within(discard..self.filled, 0);
        self.filled -= discard;
        if done.is_err() {
            self.alert(io, room).await;
        }
        done
    }

    /// Tell the server why we leave. Whether it arrives does not matter.
    async fn alert(&mut self, io: &mut impl Write, room: &mut Room<'_>) {
        let status = self.conn.process_tls_records(&mut room.incoming[..self.filled]);
        if let Ok(ConnectionState::EncodeTlsData(mut e)) = status.state
            && let Ok(n) = e.encode(room.outgoing)
        {
            let _ = send(io, &room.outgoing[..n]).await;
        }
    }

    /// Data from the server; 0 when it has said that this was all. A
    /// connection that ends without saying so is [`Error::Cut`].
    pub async fn read(
        &mut self,
        io: &mut (impl Read + Write),
        room: &mut Room<'_>,
        out: &mut [u8],
    ) -> Result<usize, Error> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            let rest = self.plain.get(self.at..).unwrap_or_default();
            if !rest.is_empty() {
                let n = rest.len().min(out.len());
                out[..n].copy_from_slice(&rest[..n]);
                self.at += n;
                return Ok(n);
            }
            if self.closed {
                return Ok(0);
            }
            match self.step(io, room, &mut Wish::None).await? {
                Step::Again => {}
                Step::Closed => self.closed = true,
                Step::Read | Step::Ready => self.receive(io, room).await?,
            }
        }
    }

    pub async fn write_all(&mut self, io: &mut impl Write, room: &mut Room<'_>, data: &[u8]) -> Result<(), Error> {
        for piece in data.chunks(room.outgoing.len().saturating_sub(AROUND).max(1)) {
            self.fulfil(io, room, Wish::Send(piece)).await?;
        }
        Ok(())
    }

    /// Say that nothing more will come.
    pub async fn close(&mut self, io: &mut impl Write, room: &mut Room<'_>) {
        let _ = self.fulfil(io, room, Wish::Close).await;
    }

    async fn fulfil(&mut self, io: &mut impl Write, room: &mut Room<'_>, mut wish: Wish<'_>) -> Result<(), Error> {
        while !matches!(wish, Wish::None) {
            match self.step(io, room, &mut wish).await? {
                Step::Again | Step::Ready => {}
                Step::Read => return Err(Error::Cut),
                // Their side is done; ours may still speak.
                Step::Closed if !self.closed => self.closed = true,
                Step::Closed => return Err(Error::Cut),
            }
        }
        Ok(())
    }
}

async fn send(io: &mut impl Write, data: &[u8]) -> Result<(), Error> {
    io.write_all(data).await.map_err(|_| Error::Cut)?;
    io.flush().await.map_err(|_| Error::Cut)
}

/// A connection with its transport, for protocols other than http.
pub struct Stream<'b, S> {
    session: Session,
    io: S,
    room: Room<'b>,
}

impl<'b, S: Read + Write> Stream<'b, S> {
    /// `incoming` needs [`INCOMING`] bytes, `outgoing` [`OUTGOING`].
    pub async fn open(tls: &Tls, host: &str, mut io: S, mut room: Room<'b>) -> Result<Self, Error> {
        let mut session = Session::begin(tls, host)?;
        session.shake(&mut io, &mut room).await?;
        Ok(Self { session, io, room })
    }

    pub async fn close(mut self) -> S {
        self.session.close(&mut self.io, &mut self.room).await;
        self.io
    }
}

impl<S> ErrorType for Stream<'_, S> {
    type Error = Error;
}

impl<S: Read + Write> Read for Stream<'_, S> {
    async fn read(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        self.session.read(&mut self.io, &mut self.room, out).await
    }
}

impl<S: Read + Write> Write for Stream<'_, S> {
    async fn write(&mut self, data: &[u8]) -> Result<usize, Error> {
        self.session.write_all(&mut self.io, &mut self.room, data).await.map(|()| data.len())
    }
    async fn flush(&mut self) -> Result<(), Error> {
        Ok(())
    }
}
