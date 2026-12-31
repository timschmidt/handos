// TODO: for fixed_ names, remove once they're removed
#![allow(non_upper_case_globals)]
#![cfg_attr(fuzzing, allow(dead_code))]
#![cfg_attr(fuzzing, allow(unreachable_code))]
#![cfg_attr(fuzzing, allow(unused_variables))]

#[allow(unused_imports)]
use {
    crate::error::{Error, Result, TrapBug},
    log::{debug, error, info, log, trace, warn},
};

use core::{fmt, marker::PhantomData};

use digest::Digest;
#[cfg(feature = "mlkem")]
use ml_kem::{
    B32, Ciphertext, DecapsulationKey, Key, KeyExport, MlKem768, Seed, SharedKey,
    kem::{Decapsulate, EncapsulationKey},
};
use sha2::{Sha256, Sha512};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::*;
use encrypt::{Cipher, Integ, KeysRecv, KeysSend};
use event::ServEventId;
use ident::RemoteVersion;
use namelist::{LocalNames, NameList};
use packets::{KexCookie, Packet, PubKey, Signature};
use random::Rand;
use sign::SigType;
use sshnames::*;
use sshwire::{
    BinString, Blob, SSHEncode, SSHWireDigestUpdate, hash_mpint, hash_ser,
    hash_ser_length,
};
use traffic::TrafSend;

// sntrup761 uses sha512
const MAX_SESSID: usize = 64;
pub type SessId = heapless::Vec<u8, MAX_SESSID>;

// TODO this will be configurable.
const fixed_options_kex: &[&str] = &[
    #[cfg(feature = "mlkem")]
    SSH_NAME_MLKEM_X25519,
    #[cfg(feature = "sntrup761")]
    SSH_NAME_SNTRUP_X25519,
    #[cfg(feature = "sntrup761")]
    SSH_NAME_SNTRUP_X25519_OPENSSH,
    SSH_NAME_CURVE25519,
    SSH_NAME_CURVE25519_LIBSSH,
];

/// Options that can't be negotiated
const marker_only_kexs: &[&str] = &[
    SSH_NAME_EXT_INFO_C,
    SSH_NAME_EXT_INFO_S,
    SSH_NAME_KEXGUESS2,
    SSH_NAME_STRICT_KEX_C,
    SSH_NAME_STRICT_KEX_S,
];

const fixed_options_hostsig: &[&str] = &[
    SSH_NAME_ED25519,
    #[cfg(feature = "ecdsa256")]
    SSH_NAME_ECDSA256,
    #[cfg(feature = "rsa")]
    SSH_NAME_RSA_SHA256,
    #[cfg(feature = "mldsa")]
    SSH_NAME_MLDSA44_ED25519,
    #[cfg(feature = "mldsa87")]
    SSH_NAME_MLDSA87_P384,
];

const fixed_options_cipher: &[&str] = &[SSH_NAME_CHAPOLY, SSH_NAME_AES256_CTR];
const fixed_options_mac: &[&str] = &[SSH_NAME_HMAC_SHA256];
const fixed_options_comp: &[&str] = &[SSH_NAME_NONE];

#[derive(Debug)]
pub(crate) struct AlgoConfig {
    kexs: LocalNames,
    hostsig: LocalNames,
    ciphers: LocalNames,
    macs: LocalNames,
    comps: LocalNames,
}

impl AlgoConfig {
    /// Creates the standard algorithm configuration
    /// TODO: ext-info-s and ext-info-c
    pub fn new(is_client: bool) -> Self {
        // OK unwrap: static arrays are < MAX_LOCAL_NAMES
        let mut kexs: LocalNames = fixed_options_kex.try_into().unwrap();

        // Only clients are interested in ext-info
        // TODO perhaps it could go behind cfg rsa?
        if is_client {
            // OK unwrap: static arrays are <= MAX_LOCAL_NAMES
            kexs.0.push(SSH_NAME_EXT_INFO_C).unwrap();
            kexs.0.push(SSH_NAME_STRICT_KEX_C).unwrap();
        } else {
            kexs.0.push(SSH_NAME_STRICT_KEX_S).unwrap();
        }

        // OK unwrap: static arrays are <= MAX_LOCAL_NAMES
        kexs.0.push(SSH_NAME_KEXGUESS2).unwrap();

        AlgoConfig {
            kexs,
            hostsig: fixed_options_hostsig.try_into().unwrap(),
            ciphers: fixed_options_cipher.try_into().unwrap(),
            macs: fixed_options_mac.try_into().unwrap(),
            comps: fixed_options_comp.try_into().unwrap(),
        }
    }
}

/// The current state of the Kex
#[expect(clippy::enum_variant_names)]
#[derive(Debug)]
pub(crate) enum Kex<CS: CliServ> {
    /// No key exchange in progress
    Idle,

    /// Waiting for empty output buffer before starting a KEX
    ///
    /// Our KexInit will only be sent once the output buffer is empty,
    /// to ensure subsequent sent kex packets will fit.
    StartKexInit,

    /// Waiting for a KexInit packet, have sent one.
    KexInit {
        // Cookie sent in our KexInit packet. Kept so that we can reproduce the
        // KexInit packet when calculating the exchange hash.
        our_cookie: KexCookie,
    },

    /// Have received a KexInit, waiting for an empty output buffer to start a KEX.
    ///
    /// This is similar to SendKexInit state but keeps state
    /// from the peer's KexInit.
    StartKexDH { our_cookie: KexCookie, algos: Algos<CS>, kex_hash: KexHash },

    /// Waiting for KexDHInit (server) or KexDHReply (client)
    KexDH { algos: Algos<CS>, kex_hash: KexHash },
    /// Waiting for NewKeys. `output` is new keys to take into use
    ///
    /// Our own NewKeys message has been sent.
    NewKeys { output: KexOutput, algos: Algos<CS> },

    /// A transient state use internally to transition between other states.
    ///
    /// Returned from .take()
    /// Should only ever occur while inside a method call, a proper state
    /// will be set before returning. (Could remain set if an error occurs,
    /// but an error returned from Kex is not recoverable anyway).
    Taken,
}

/// The hash function that belongs to the key exchange method
#[derive(Debug, Clone)]
enum Hash {
    Sha256(Sha256),
    // Used by sntrup761
    #[allow(dead_code)]
    Sha512(Sha512),
}

impl Hash {
    /// Output size of the largest
    const MAX: usize = MAX_SESSID;

    /// A fresh one of the same function
    fn fresh(&self) -> Self {
        match self {
            Self::Sha256(_) => Self::Sha256(Sha256::new()),
            Self::Sha512(_) => Self::Sha512(Sha512::new()),
        }
    }

    fn size(&self) -> usize {
        match self {
            Self::Sha256(_) => Sha256::output_size(),
            Self::Sha512(_) => Sha512::output_size(),
        }
    }

    /// Writes the result to the start of `out`, and returns that part
    fn finish(self, out: &mut [u8; Self::MAX]) -> &mut [u8] {
        let out = &mut out[..self.size()];
        // OK unwrap, the size is right
        match self {
            Self::Sha256(h) => h.finalize_into((&mut *out).try_into().unwrap()),
            Self::Sha512(h) => h.finalize_into((&mut *out).try_into().unwrap()),
        }
        out
    }
}

impl SSHWireDigestUpdate for Hash {
    fn digest_update(&mut self, data: &[u8]) {
        match self {
            Self::Sha256(h) => h.update(data),
            Self::Sha512(h) => h.update(data),
        }
    }
}

/// The exchange hash H, as it is signed: without a length
struct SignedHash<'a>(&'a [u8]);

impl SSHEncode for SignedHash<'_> {
    fn enc(&self, s: &mut dyn sshwire::SSHSink) -> sshwire::WireResult<()> {
        s.push(self.0)
    }
}

#[derive(Debug)]
pub(crate) struct KexHash {
    hash_ctx: Hash,
}

// kexhash state. progessively include version idents, kexinit payloads, hostsig, e/f, secret
impl KexHash {
    fn new<CS: CliServ>(
        hash_ctx: Hash,
        algo_conf: &AlgoConfig,
        our_cookie: &KexCookie,
        remote_version: &RemoteVersion,
        remote_kexinit: &packets::Packet,
    ) -> Result<Self> {
        // RFC4253 section 8:
        // The hash H is computed as the HASH hash of the concatenation of the
        // following:
        //    string    V_C, the client's identification string (CR and LF
        //              excluded)
        //    string    V_S, the server's identification string (CR and LF
        //              excluded)
        //    string    I_C, the payload of the client's SSH_MSG_KEXINIT
        //    string    I_S, the payload of the server's SSH_MSG_KEXINIT
        //    string    K_S, the host key
        //    mpint     e, exchange value sent by the client (aka q_c)
        //    mpint     f, exchange value sent by the server (aka q_s)
        //    mpint     K, the shared secret

        let mut kh = KexHash { hash_ctx };
        let remote_version = remote_version.version().trap()?;
        // Recreate our own kexinit packet to hash.
        let own_kexinit = make_kexinit(our_cookie, algo_conf);
        if CS::is_client() {
            kh.hash_slice(ident::OUR_VERSION);
            kh.hash_slice(remote_version);
            hash_ser_length(&mut kh.hash_ctx, &own_kexinit)?;
            hash_ser_length(&mut kh.hash_ctx, remote_kexinit)?;
        } else {
            kh.hash_slice(remote_version);
            kh.hash_slice(ident::OUR_VERSION);
            hash_ser_length(&mut kh.hash_ctx, remote_kexinit)?;
            hash_ser_length(&mut kh.hash_ctx, &own_kexinit)?
        }
        // The remainder of hash_ctx is updated after kexdhreply

        Ok(kh)
    }

    /// Hash the server signing public key
    fn hash_hostkey(&mut self, host_key: &PubKey) -> Result<()> {
        hash_ser_length(&mut self.hash_ctx, host_key)
    }

    /// Hash shared secret derivation q_c/q_s (aka e/f)
    fn hash_pubkeys(&mut self, q_c: &[u8], q_s: &[u8]) -> Result<()> {
        // TODO: q_c and q_s need to be padded as mpint (extra 0x00 if high bit set)
        // for ecdsa and DH modes, but not for curve25519.

        self.hash_slice(q_c);
        self.hash_slice(q_s);
        Ok(())
    }

    /// Compute the remainder of the hash. KexHash is of no use afterwards
    fn finish(&mut self, k: &KexKey) -> SessId {
        k.hash(&mut self.hash_ctx);
        let fresh = self.hash_ctx.fresh();
        let mut h = [0u8; Hash::MAX];
        let h = core::mem::replace(&mut self.hash_ctx, fresh).finish(&mut h);
        // OK unwrap, hash sized
        SessId::from_slice(h).unwrap()
    }

    // Hashes a slice, with added u32 length prefix.
    fn hash_slice(&mut self, v: &[u8]) {
        let _ = hash_ser(&mut self.hash_ctx, &BinString(v));
    }
}

/// K shared secret from rfc4253.
#[allow(unused)]
enum KexKey<'a> {
    /// curve25519 and older KEXes encode as a mpint
    Mpint(&'a [u8]),
    /// mlkem and sntrup hybrids encode as a SSH string
    String(&'a [u8]),
}

impl<'a> KexKey<'a> {
    fn hash(&self, hash_ctx: &mut impl SSHWireDigestUpdate) {
        match self {
            Self::Mpint(k) => hash_mpint(hash_ctx, k),
            Self::String(k) => {
                let _ = hash_ser(hash_ctx, &BinString(k));
            }
        }
    }
}

/// Records the chosen algorithms while key exchange proceeds
#[derive(Debug)]
pub(crate) struct Algos<CS: CliServ> {
    pub kex: SharedSecret,
    pub hostsig: SigType,
    pub cipher_enc: Cipher,
    pub cipher_dec: Cipher,
    pub integ_enc: Integ,
    pub integ_dec: Integ,

    // If first_kex_packet_follows was set in SSH_MSG_KEXINIT but the
    // guessed algorithms don't match, we discard the next message (RFC4253 Sec 7).
    // This flag is reset to `false` after the packet has been discarded.
    //
    // We allow it for client or server, though it doesn't make much sense
    // for a server to guess a kexdhreply message - the signature will be wrong.
    pub discard_next: bool,

    // whether the remote side supports ext-info
    pub send_ext_info: bool,

    // whether the remote side supports strict kex. will be ignored
    // for non-first KEX
    pub strict_kex: bool,

    pub _cs: PhantomData<CS>,
}

impl<CS: CliServ> fmt::Display for Algos<CS> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (cc, cs, mc, ms) = if CS::is_client() {
            (&self.cipher_enc, &self.cipher_dec, &self.integ_enc, &self.integ_dec)
        } else {
            (&self.cipher_dec, &self.cipher_enc, &self.integ_dec, &self.integ_enc)
        };

        write!(
            f,
            "Negotiated algorithms {{\nkex {}\nhostkey {}\ncipher c->s {}\ncipher s->c {}\nmac c->s {}\nmac s->c {}\n}}",
            self.kex,
            self.hostsig.algorithm_name(),
            cc,
            cs,
            mc,
            ms
        )
    }
}

impl Algos<Client> {
    #[cfg(test)]
    pub fn test_swap_to_server(self) -> Algos<Server> {
        Algos {
            kex: self.kex,
            hostsig: self.hostsig,
            // Swap enc and dec
            cipher_enc: self.cipher_dec,
            cipher_dec: self.cipher_enc,
            integ_enc: self.integ_dec,
            integ_dec: self.integ_enc,
            discard_next: self.discard_next,
            send_ext_info: self.send_ext_info,
            strict_kex: self.strict_kex,
            _cs: PhantomData,
        }
    }
}

impl KexCookie {
    fn generate(rng: &mut Rand) -> Result<Self> {
        let mut c = KexCookie([0; _]);
        rng.fill(&mut c.0)?;
        Ok(c)
    }
}

impl<CS: CliServ> Kex<CS> {
    pub fn new() -> Self {
        Kex::Idle
    }

    /// Start a kexinit. Must be called from Idle state.
    pub fn start_kexinit(&mut self, s: &mut TrafSend) {
        debug_assert!(matches!(self, Kex::Idle));
        s.set_drain_output(true);
        *self = Kex::StartKexInit
    }

    fn take(&mut self) -> Self {
        debug_assert!(!matches!(self, Kex::Taken));
        core::mem::replace(self, Kex::Taken)
    }

    /// Test if a KEX is in progress.
    ///
    /// This is from a sending perspective. Returns true after KexInit
    /// has been sent and before NewKeys has been sent.
    /// During that interval non-KEX packets are disallowed.
    pub fn is_sending(&self) -> bool {
        matches!(self, Kex::KexInit { .. } | Kex::KexDH { .. })
    }

    /// Test if a KEX is in progress from a receiving perspective.
    ///
    /// true after KexInit has been received and before NewKeys has been received.
    pub fn is_receiving(&self) -> bool {
        matches!(
            self,
            Kex::KexDH { .. } | Kex::StartKexDH { .. } | Kex::NewKeys { .. }
        )
    }

    pub fn progress(&mut self, conf: &AlgoConfig, s: &mut TrafSend) -> Result<()> {
        // Send KexInit if TrafOut has drained.
        // TODO: It isn't necessary for TrafOut to drain entirely, it would be OK
        // to instead check that it has adequate space for all the packets
        // that would be sent in a KEX sequence.
        trace!("{self:?}");
        match self {
            Kex::Idle => {
                if s.is_rekey_needed() {
                    self.start_kexinit(s);
                }
            }
            Kex::StartKexInit => {
                if s.is_drained() {
                    s.set_drain_output(false);
                    let our_cookie = KexCookie::generate(s.rng())?;
                    s.send(make_kexinit(&our_cookie, conf))?;
                    *self = Kex::KexInit { our_cookie };
                }
            }
            Kex::StartKexDH { .. } => {
                if s.is_drained() {
                    s.set_drain_output(false);
                    self.start_kexdh(conf, s)?;
                    self.send_kexdhinit(s)?;
                }
            }
            Kex::KexInit { .. } | Kex::KexDH { .. } | Kex::NewKeys { .. } => {
                // waiting for incoming packets, no progress
            }
            Kex::Taken => return Error::bug(),
        }
        Ok(())
    }

    #[inline(never)]
    fn start_kexdh(&mut self, conf: &AlgoConfig, s: &mut TrafSend) -> Result<()> {
        let Kex::StartKexDH { our_cookie, algos, kex_hash } = self.take() else {
            return Error::bug();
        };
        s.send(make_kexinit(&our_cookie, conf))?;
        *self = Kex::KexDH { algos, kex_hash };
        Ok(())
    }

    /// A client's first message in state KexDH
    ///
    /// Apart from what leads to that state: this needs much stack, and the
    /// large frames of the others must be gone by then.
    fn send_kexdhinit(&mut self, s: &mut TrafSend) -> Result<()> {
        match self {
            Kex::KexDH { algos, .. } if CS::is_client() => {
                algos.kex.send_kexdhinit(s)
            }
            _ => Ok(()),
        }
    }

    pub fn handle_kexinit(
        &mut self,
        remote_kexinit: packets::KexInit,
        algo_conf: &AlgoConfig,
        remote_version: &RemoteVersion,
        first_kex: bool,
        s: &mut TrafSend,
    ) -> Result<()> {
        self.agree(remote_kexinit, algo_conf, remote_version, first_kex, s)?;
        // Later if our own KexInit wasn't sent yet, see progress()
        self.send_kexdhinit(s)
    }

    /// The key exchange method that was agreed on, while the exchange runs
    pub fn method(&self) -> Option<&'static str> {
        match self {
            Kex::StartKexDH { algos, .. }
            | Kex::KexDH { algos, .. }
            | Kex::NewKeys { algos, .. } => Some(algos.kex.name()),
            _ => None,
        }
    }

    #[inline(never)]
    fn agree(
        &mut self,
        remote_kexinit: packets::KexInit,
        algo_conf: &AlgoConfig,
        remote_version: &RemoteVersion,
        first_kex: bool,
        s: &mut TrafSend,
    ) -> Result<()> {
        let our_cookie = match self {
            Kex::KexInit { our_cookie } => our_cookie.clone(),
            Kex::Idle | Kex::StartKexInit => KexCookie::generate(s.rng())?,
            _ => {
                // already received a KexInit
                return error::PacketWrong.fail();
            }
        };

        // start is set when a KexInit hasn't yet been sent.
        let start = matches!(self, Kex::Idle | Kex::StartKexInit);

        let algos = Self::algo_negotiation(&remote_kexinit, algo_conf, s.rng())?;
        debug!("{algos}");

        if first_kex && algos.strict_kex && s.recv_seq() != 1 {
            debug!("kexinit has strict kex but wasn't first packet");
            return error::PacketWrong.fail();
        }
        if first_kex && algos.strict_kex {
            // strict-kex in initial KEXINIT enables it
            s.enable_strict_kex();
        }

        let kex_hash = KexHash::new::<CS>(
            algos.kex.hash(),
            algo_conf,
            &our_cookie,
            remote_version,
            &remote_kexinit.into(),
        )?;

        *self = if start {
            if matches!(self, Kex::Idle) {
                s.set_drain_output(true);
            }
            // client kexdhinit will be sent after KexInit is sent.
            Kex::StartKexDH { our_cookie, algos, kex_hash }
        } else {
            Kex::KexDH { algos, kex_hash }
        };
        Ok(())
    }

    #[inline(never)]
    pub fn handle_newkeys(
        &mut self,
        sess_id: &mut Option<SessId>,
        s: &mut TrafSend,
    ) -> Result<()> {
        if let Kex::NewKeys { output, algos } = self.take() {
            // We will have already sent our own NewKeys message if we reach thi
            // state, so can unwrap sess_id.
            let sess_id = sess_id.as_ref().unwrap();
            let dec = KeysRecv::new(&output, sess_id, &algos);
            s.rekey_recv(dec);
            *self = Kex::Idle;
            Ok(())
        } else {
            error::PacketWrong.fail()
        }
    }

    /// Perform SSH algorithm negotiation
    fn algo_negotiation(
        p: &packets::KexInit,
        conf: &AlgoConfig,
        rng: &mut Rand,
    ) -> Result<Algos<CS>> {
        let kexguess2 = p.kex.has_algo(SSH_NAME_KEXGUESS2);

        // For each algorithm we select the first name in the client's
        // list that is also present in the server's list.
        let kex_method = p
            .kex
            .first_match(CS::is_client(), &conf.kexs)?
            .ok_or(Error::AlgoNoMatch { algo: "kex" })?;

        // Certain kex method names aren't actual algorithms, just markers.
        // If they are negotiated it means no valid method matched
        if marker_only_kexs.contains(&kex_method) {
            return Err(Error::AlgoNoMatch { algo: "kex" });
        }

        let kex = SharedSecret::from_name(kex_method, rng)?;
        let goodguess_kex = if kexguess2 {
            p.kex.first() == kex_method
        } else {
            p.kex.first() == conf.kexs.first()
        };

        // we only send MSG_EXT_INFO to a client, don't look
        // for SSH_NAME_EXT_INFO_S
        let send_ext_info = if CS::is_client() {
            false
        } else {
            p.kex.has_algo(SSH_NAME_EXT_INFO_C)
        };

        // we always send strict-kex, so just check if the other had it
        let other_strict = if CS::is_client() {
            SSH_NAME_STRICT_KEX_S
        } else {
            SSH_NAME_STRICT_KEX_C
        };
        let strict_kex = p.kex.has_algo(other_strict);

        debug!("hostsig {:?}    vs   {:?}", p.hostsig, conf.hostsig);
        let hostsig_method = p
            .hostsig
            .first_match(CS::is_client(), &conf.hostsig)?
            .ok_or(Error::AlgoNoMatch { algo: "hostkey" })?;
        let hostsig = SigType::from_name(hostsig_method)?;
        let goodguess_hostkey = if kexguess2 {
            p.hostsig.first() == hostsig_method
        } else {
            p.hostsig.first() == conf.hostsig.first()
        };

        // Switch between client/server tx/rx
        let c2s = (&p.cipher_c2s, &p.mac_c2s, &p.comp_c2s);
        let s2c = (&p.cipher_s2c, &p.mac_s2c, &p.comp_s2c);
        let ((cipher_tx, mac_tx, comp_tx), (cipher_rx, mac_rx, comp_rx)) =
            if CS::is_client() { (c2s, s2c) } else { (s2c, c2s) };

        let n = cipher_tx
            .first_match(CS::is_client(), &conf.ciphers)?
            .ok_or(Error::AlgoNoMatch { algo: "encryption" })?;
        let cipher_enc = Cipher::from_name(n)?;
        let n = cipher_rx
            .first_match(CS::is_client(), &conf.ciphers)?
            .ok_or(Error::AlgoNoMatch { algo: "encryption" })?;
        let cipher_dec = Cipher::from_name(n)?;

        // We ignore mac algorithms for AEAD ciphers
        let integ_enc = if let Some(integ) = cipher_enc.integ() {
            integ
        } else {
            let n = mac_tx
                .first_match(CS::is_client(), &conf.macs)?
                .ok_or(Error::AlgoNoMatch { algo: "mac" })?;
            Integ::from_name(n)?
        };
        let integ_dec = if let Some(integ) = cipher_dec.integ() {
            integ
        } else {
            let n = mac_rx
                .first_match(CS::is_client(), &conf.macs)?
                .ok_or(Error::AlgoNoMatch { algo: "mac" })?;
            Integ::from_name(n)?
        };

        // Compression only matches "none", we don't need further handling
        // at the moment.
        comp_tx
            .first_match(CS::is_client(), &conf.comps)?
            .ok_or(Error::AlgoNoMatch { algo: "compression" })?;
        comp_rx
            .first_match(CS::is_client(), &conf.comps)?
            .ok_or(Error::AlgoNoMatch { algo: "compression" })?;

        // Ignore language fields at present. Unsure which implementations
        // use it, possibly SunSSH

        let discard_next = p.first_follows && !(goodguess_kex && goodguess_hostkey);

        Ok(Algos {
            kex,
            hostsig,
            cipher_enc,
            cipher_dec,
            integ_enc,
            integ_dec,
            discard_next,
            send_ext_info,
            strict_kex,
            _cs: PhantomData,
        })
    }

    pub fn is_strict(&self) -> bool {
        match self {
            Kex::StartKexDH { algos, .. }
            | Kex::KexDH { algos, .. }
            | Kex::NewKeys { algos, .. } => algos.strict_kex,
            _ => false,
        }
    }

    pub fn handle_kexdhreply(&self) -> Result<DispatchEvent> {
        if !CS::is_client() {
            trace!("kexdhreply not client");
            return error::SSHProto.fail();
        }

        if !matches!(self, Kex::KexDH { .. }) {
            return error::PacketWrong.fail();
        }
        Ok(DispatchEvent::CliEvent(event::CliEventId::Hostkey))
    }

    pub fn handle_kexdhinit(&mut self) -> Result<DispatchEvent> {
        if CS::is_client() {
            trace!("kexdhinit not server");
            return error::SSHProto.fail();
        }

        if let Kex::KexDH { algos, .. } = self {
            if algos.discard_next {
                algos.discard_next = false;
                // Ignore this packet
                return Ok(DispatchEvent::None);
            }
        } else {
            return error::PacketWrong.fail();
        }

        Ok(DispatchEvent::ServEvent(ServEventId::Hostkeys))
    }

    /// Send NewKeys and switch to next encryption key.
    ///
    /// To be called in Self::Taken state.
    fn send_newkeys(
        &mut self,
        output: KexOutput,
        algos: Algos<CS>,
        sess_id: &mut Option<SessId>,
        s: &mut TrafSend,
    ) -> Result<()> {
        debug_assert!(matches!(self, Self::Taken));

        s.send(packets::NewKeys {})?;
        // Switch to new encryption keys after sending NewKeys

        // The first KEX's H becomes the persistent sess_id
        let sess_id = sess_id.get_or_insert(output.h.clone());
        let enc = KeysSend::new(&output, sess_id, &algos);
        s.rekey_send(enc);
        *self = Kex::NewKeys { output, algos };
        Ok(())
    }
}

impl Kex<Client> {
    pub fn resume_kexdhreply(
        &mut self,
        p: &packets::KexDHReply,
        sess_id: &mut Option<SessId>,
        s: &mut TrafSend,
    ) -> Result<()> {
        trace!("resume");
        if let Kex::KexDH { algos, .. } = self {
            if algos.discard_next {
                algos.discard_next = false;
                // Ignore this packet
                return Ok(());
            }
        }

        // The large steps run on the state where it is: moved to the stack it
        // would stay there below them.
        let output = match self {
            Kex::KexDH { algos, kex_hash } => {
                SharedSecret::handle_kexdhreply(algos, kex_hash, p)
            }
            // Already checked in handle_kexdhreply
            _ => return Error::bug(),
        };
        self.finish_kexdhreply(output, sess_id, s)
    }

    #[inline(never)]
    fn finish_kexdhreply(
        &mut self,
        output: Result<KexOutput>,
        sess_id: &mut Option<SessId>,
        s: &mut TrafSend,
    ) -> Result<()> {
        // Taken in any case: no reply is tried twice
        if let Kex::KexDH { algos, .. } = self.take() {
            self.send_newkeys(output?, algos, sess_id, s)
            // TODO could send ext_info here on first_kex
        } else {
            Error::bug()
        }
    }
}

impl Kex<Server> {
    pub fn resume_kexdhinit(
        &mut self,
        p: &packets::KexDHInit,
        first_kex: bool,
        keys: &[&SignKey],
        sess_id: &mut Option<SessId>,
        s: &mut TrafSend,
    ) -> Result<()> {
        if let Kex::KexDH { mut algos, mut kex_hash } = self.take() {
            let ext_info = algos.send_ext_info;

            let output = SharedSecret::handle_kexdhinit(
                &mut algos,
                &mut kex_hash,
                keys,
                p,
                s,
            )?;
            self.send_newkeys(output, algos, sess_id, s)?;

            if first_kex && ext_info {
                self.send_ext_info(s)?;
            }
            Ok(())
        } else {
            // Already checked in handle_kexdhinit
            Error::bug()
        }
    }

    // Not inherently server-only, but no client use yet in sunset.
    pub fn send_ext_info(&self, s: &mut TrafSend) -> Result<()> {
        const SERVER_SIG_ALGS: &[&str] = &[
            #[cfg(feature = "rsa")]
            SSH_NAME_RSA_SHA256,
            SSH_NAME_ED25519,
            #[cfg(feature = "mldsa")]
            SSH_NAME_MLDSA44_ED25519,
            #[cfg(feature = "mldsa87")]
            SSH_NAME_MLDSA87_P384,
        ];
        if cfg!(feature = "rsa") {
            // OK unwrap: namelist has capacity
            let algs = SERVER_SIG_ALGS.try_into().unwrap();
            let ext =
                packets::ExtInfo { server_sig_algs: Some(NameList::Local(&algs)) };
            s.send(ext)?;
        }
        Ok(())
    }
}

#[derive(Debug, ZeroizeOnDrop)]
pub(crate) enum SharedSecret {
    KexCurve25519(KexCurve25519),
    #[cfg(feature = "mlkem")]
    KexMlkemX25519(Hybrid<mlkem::MlKem>),
    #[cfg(feature = "sntrup761")]
    KexSntrupX25519(Hybrid<sntrup::Sntrup>),
}

impl fmt::Display for SharedSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl SharedSecret {
    /// The method's main name, not an alias
    pub fn name(&self) -> &'static str {
        match self {
            Self::KexCurve25519(_) => SSH_NAME_CURVE25519,
            #[cfg(feature = "mlkem")]
            Self::KexMlkemX25519(_) => SSH_NAME_MLKEM_X25519,
            #[cfg(feature = "sntrup761")]
            Self::KexSntrupX25519(_) => SSH_NAME_SNTRUP_X25519,
        }
    }

    pub fn from_name(name: &'static str, rng: &mut Rand) -> Result<Self> {
        match name {
            SSH_NAME_CURVE25519 | SSH_NAME_CURVE25519_LIBSSH => {
                Ok(SharedSecret::KexCurve25519(KexCurve25519::new(rng)?))
            }
            #[cfg(feature = "mlkem")]
            SSH_NAME_MLKEM_X25519 => {
                Ok(SharedSecret::KexMlkemX25519(Hybrid::new(rng)?))
            }
            #[cfg(feature = "sntrup761")]
            SSH_NAME_SNTRUP_X25519 | SSH_NAME_SNTRUP_X25519_OPENSSH => {
                Ok(SharedSecret::KexSntrupX25519(Hybrid::new(rng)?))
            }
            _ => Error::bug(),
        }
    }

    fn hash(&self) -> Hash {
        match self {
            Self::KexCurve25519(_) => Hash::Sha256(Sha256::new()),
            #[cfg(feature = "mlkem")]
            Self::KexMlkemX25519(_) => Hash::Sha256(Sha256::new()),
            #[cfg(feature = "sntrup761")]
            Self::KexSntrupX25519(_) => Hash::Sha512(Sha512::new()),
        }
    }

    // Not inlined, since the making of an ML-KEM key below needs much stack
    #[inline(never)]
    fn send_kexdhinit(&mut self, s: &mut TrafSend) -> Result<()> {
        #[allow(unused_mut, unused_variables)]
        let mut buf = [0u8; HYBRID_MAX];
        let q_c = match self {
            Self::KexCurve25519(k) => k.pubkey(),
            #[cfg(feature = "mlkem")]
            Self::KexMlkemX25519(k) => k.init_client(s.rng(), &mut buf)?,
            #[cfg(feature = "sntrup761")]
            Self::KexSntrupX25519(k) => k.init_client(s.rng(), &mut buf)?,
        };
        Self::send_public(q_c, s)
    }

    #[inline(never)]
    fn send_public(q_c: &[u8], s: &mut TrafSend) -> Result<()> {
        let q_c = BinString(q_c);
        let p: Packet = packets::KexDHInit { q_c }.into();
        s.send(p)
    }

    // client only
    fn handle_kexdhreply(
        algos: &mut Algos<Client>,
        kex_hash: &mut KexHash,
        p: &packets::KexDHReply,
    ) -> Result<KexOutput> {
        kex_hash.hash_hostkey(&p.k_s.0)?;
        // consumes the sharedsecret private key in algos
        let kex_out = match &mut algos.kex {
            SharedSecret::KexCurve25519(k) => k.secret(p.q_s.0, kex_hash, true),
            #[cfg(feature = "mlkem")]
            SharedSecret::KexMlkemX25519(k) => {
                k.secret_decap_client(p.q_s.0, kex_hash)
            }
            #[cfg(feature = "sntrup761")]
            SharedSecret::KexSntrupX25519(k) => {
                k.secret_decap_client(p.q_s.0, kex_hash)
            }
        }?;

        Self::check_signature(algos.hostsig, &kex_out, p)?;
        Ok(kex_out)
    }

    #[inline(never)]
    fn check_signature(
        hostsig: SigType,
        kex_out: &KexOutput,
        p: &packets::KexDHReply,
    ) -> Result<()> {
        let h = SignedHash(&kex_out.h);
        trace!("verify  h {:02x?}", h.0);
        // TODO: error message on signature failure.
        hostsig
            .verify(&p.k_s.0, &h, &p.sig.0)
            .inspect_err(|_| warn!("Bad host signature"))?;
        debug!("Hostkey signature is valid");
        Ok(())
    }

    // server only. consumes algos and kex_hash
    fn handle_kexdhinit(
        algos: &mut Algos<Server>,
        kex_hash: &mut KexHash,
        keys: &[&SignKey],
        p: &packets::KexDHInit,
        s: &mut TrafSend,
    ) -> Result<KexOutput> {
        if keys.is_empty() {
            debug!("Hostkey list is empty");
            return error::BadUsage.fail();
        }

        let hostkey = keys.iter().find(|k| k.can_sign(algos.hostsig));
        let hostkey = hostkey.ok_or_else(|| {
            // TODO: hostkeys should be requested
            // earlier and used for kexinit algorithm negotiation too,
            // so then this shouldn't fail here.
            debug!("No suitable hostkey provided");
            error::BadUsage.build()
        })?;

        kex_hash.hash_hostkey(&hostkey.pubkey())?;

        #[allow(unused_mut, unused_variables)]
        let mut buf = [0u8; HYBRID_MAX];
        let (kex_out, pubkey) = match &mut algos.kex {
            SharedSecret::KexCurve25519(k) => {
                (k.secret(p.q_c.0, kex_hash, false)?, k.pubkey())
            }
            #[cfg(feature = "mlkem")]
            SharedSecret::KexMlkemX25519(k) => {
                k.secret_encap_server(p.q_c.0, kex_hash, s.rng(), &mut buf)?
            }
            #[cfg(feature = "sntrup761")]
            SharedSecret::KexSntrupX25519(k) => {
                k.secret_encap_server(p.q_c.0, kex_hash, s.rng(), &mut buf)?
            }
        };

        Self::send_kexdhreply(&kex_out, pubkey, hostkey, s)?;
        Ok(kex_out)
    }

    // server only
    pub fn send_kexdhreply(
        ko: &KexOutput,
        kex_pub: &[u8],
        hostkey: &SignKey,
        s: &mut TrafSend,
    ) -> Result<()> {
        let q_s = BinString(kex_pub);

        let k_s = Blob(hostkey.pubkey());
        trace!("sign kexreply h {:02x?}", ko.h.as_slice());
        let sig = hostkey.sign(&SignedHash(&ko.h))?;
        let sig: Signature = (&sig).into();
        let sig = Blob(sig);
        s.send(packets::KexDHReply { k_s, q_s, sig })
    }
}

pub fn make_kexinit<'a>(cookie: &KexCookie, conf: &'a AlgoConfig) -> Packet<'a> {
    packets::KexInit {
        cookie: cookie.clone(),
        kex: (&conf.kexs).into(),
        hostsig: (&conf.hostsig).into(),
        cipher_c2s: (&conf.ciphers).into(),
        cipher_s2c: (&conf.ciphers).into(),
        mac_c2s: (&conf.macs).into(),
        mac_s2c: (&conf.macs).into(),
        comp_c2s: (&conf.comps).into(),
        comp_s2c: (&conf.comps).into(),
        lang_c2s: NameList::empty(),
        lang_s2c: NameList::empty(),
        first_follows: false,
        reserved: 0,
    }
    .into()
}

// TODO ZeroizeOnDrop. Sha256 doesn't support it yet.
// https://github.com/RustCrypto/hashes/issues/87
pub(crate) struct KexOutput {
    /// `H` for this exchange, conn takes the first as sess_id
    h: SessId,
    /// An digest instance that has already hashed `HASH(K || H` (see rfc4253).
    partial_hash: Hash,
}

impl fmt::Debug for KexOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KexOutput").finish_non_exhaustive()
    }
}

impl KexOutput {
    /// Older algorithms define K shared secret to be a mpint.
    /// mlkem and sntrup define it as a string.
    fn new(k: KexKey, kex_hash: &mut KexHash) -> Self {
        let h = kex_hash.finish(&k);

        let mut partial_hash = kex_hash.hash_ctx.fresh();

        k.hash(&mut partial_hash);
        partial_hash.digest_update(&h);

        KexOutput { h, partial_hash }
    }

    /// Constructor from a direct SessId
    #[cfg(test)]
    pub fn new_test(k: &[u8], h: &SessId) -> Self {
        let mut partial_hash = Hash::Sha256(Sha256::new());
        hash_mpint(&mut partial_hash, k);
        partial_hash.digest_update(h);

        KexOutput { h: h.clone(), partial_hash }
    }

    /// RFC4253 7.2. `K1 = HASH(K || H || "A" || session_id)` etc
    pub fn compute_key<'a>(
        &self,
        letter: char,
        len: usize,
        out: &'a mut [u8],
        sess_id: &SessId,
    ) -> &'a [u8] {
        debug_assert!(len <= out.len());
        let hsz = self.partial_hash.size();
        let mut w = Zeroizing::new([0u8; Hash::MAX]);
        // two rounds is sufficient with sha256 and current max key
        debug_assert!(2 * hsz >= out.len());

        let l = len.min(hsz);
        let (k1, rest) = out.split_at_mut(l);
        let (k2, _) = rest.split_at_mut(len - l);

        let sess_id: &[u8] = sess_id;

        let mut hash_ctx = self.partial_hash.clone();
        // K || H is already included
        hash_ctx.digest_update(&[letter as u8]);
        hash_ctx.digest_update(sess_id);
        hash_ctx.finish(&mut w);

        // fill first part
        k1.copy_from_slice(&w[..k1.len()]);

        if !k2.is_empty() {
            // generate next block K2 = HASH(K || H || K1)
            let mut hash_ctx = self.partial_hash.clone();
            // K || H is already included
            hash_ctx.digest_update(k1);
            hash_ctx.finish(&mut w);
            k2.copy_from_slice(&w[..k2.len()]);
        }
        &out[..len]
    }
}

#[derive(ZeroizeOnDrop)]
pub(crate) struct KexCurve25519 {
    // Initialised in `new()`, cleared after deriving the secret
    ours: Option<x25519_dalek::StaticSecret>,
    // pubkey is relatively expensive to compute from the secret key
    pubkey: [u8; 32],
}

impl core::fmt::Debug for KexCurve25519 {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.debug_struct("KexCurve25519")
            .field("ours", &if self.ours.is_some() { "Some" } else { "None" })
            .field("pubkey", &self.pubkey)
            .finish()
    }
}

impl KexCurve25519 {
    fn new(rng: &mut Rand) -> Result<Self> {
        let mut secret = zeroize::Zeroizing::new([0; 32]);
        rng.fill(secret.as_mut())?;
        let ours = x25519_dalek::StaticSecret::from(*secret);
        let pubkey = x25519_dalek::PublicKey::from(&ours);
        let pubkey = pubkey.to_bytes();
        Ok(KexCurve25519 { ours: Some(ours), pubkey })
    }

    fn pubkey(&self) -> &[u8] {
        &self.pubkey
    }

    fn raw_secret(&mut self, theirs: &[u8]) -> Result<x25519_dalek::SharedSecret> {
        let theirs: [u8; 32] = theirs.try_into().map_err(|_| Error::BadKex)?;
        let theirs = theirs.into();
        let shared = self.ours.take().trap()?.diffie_hellman(&theirs);
        if !shared.was_contributory() {
            // RFC8731 section 3, abort on an all-zero secret
            return error::BadKex.fail();
        }
        Ok(shared)
    }

    fn secret(
        &mut self,
        theirs: &[u8],
        kex_hash: &mut KexHash,
        is_client: bool,
    ) -> Result<KexOutput> {
        if is_client {
            kex_hash.hash_pubkeys(self.pubkey(), theirs)?;
        } else {
            kex_hash.hash_pubkeys(theirs, self.pubkey())?;
        }
        let shsec = self.raw_secret(theirs)?;
        Ok(KexOutput::new(KexKey::Mpint(shsec.as_bytes()), kex_hash))
    }
}

/// Room for the largest `C_INIT` or `S_REPLY` of a hybrid method, ML-KEM's
#[allow(dead_code)]
const HYBRID_MAX: usize = 1184 + X25519_SIZE;
const X25519_SIZE: usize = 32;

/// A post-quantum key encapsulation method that is combined with X25519
///
/// The functions need a lot of stack: 32 kB on a 32-bit microcontroller, all
/// callers' frames not counted. Implementations put the large steps into
/// functions that are never inlined, so that their frames don't add up.
#[allow(dead_code)]
pub(crate) trait Kem {
    const PUBLIC_SIZE: usize;
    const CIPHERTEXT_SIZE: usize;
    /// What is kept between a client's C_INIT and the server's S_REPLY
    type Secret: ZeroizeOnDrop;

    /// Makes a key and writes its public part, `PUBLIC_SIZE` bytes
    fn make(
        rng: &mut Rand,
        secret: &mut Option<Self::Secret>,
        public: &mut [u8],
    ) -> Result<()>;

    /// Decapsulates `CIPHERTEXT_SIZE` bytes, and writes the public key again
    ///
    /// A ciphertext that wasn't made for this key gives a secret that nobody
    /// else has (implicit rejection). The host's signature then fails.
    fn open(
        secret: &Self::Secret,
        ct: &[u8],
        public: &mut [u8],
        shared: &mut [u8; 32],
    ) -> Result<()>;

    /// Checks a client's key of `PUBLIC_SIZE` bytes, encapsulates a secret to
    /// it, and writes the ciphertext
    fn encapsulate(
        rng: &mut Rand,
        public: &[u8],
        ct: &mut [u8],
        shared: &mut [u8; 32],
    ) -> Result<()>;
}

/// Post-quantum key encapsulation together with X25519, RFC10042 and RFC9941
#[allow(dead_code)]
pub(crate) struct Hybrid<K: Kem> {
    ecdh: KexCurve25519,
    secret: Option<K::Secret>,
}

// Both fields do it on drop
impl<K: Kem> ZeroizeOnDrop for Hybrid<K> {}

impl<K: Kem> core::fmt::Debug for Hybrid<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.debug_struct("Hybrid")
            .field("secret", &if self.secret.is_some() { "Some" } else { "None" })
            .field("ecdh", &self.ecdh)
            .finish()
    }
}

#[allow(dead_code)]
impl<K: Kem> Hybrid<K> {
    fn new(rng: &mut Rand) -> Result<Self> {
        Ok(Self { ecdh: KexCurve25519::new(rng)?, secret: None })
    }

    /// Splits C_INIT or S_REPLY of the other side, after its length was checked
    fn split(b: &[u8], pq_size: usize) -> Result<(&[u8], &[u8])> {
        if b.len() != pq_size + X25519_SIZE {
            return error::BadKex.fail();
        }
        Ok(b.split_at(pq_size))
    }

    /// Makes the post-quantum key and writes C_INIT
    fn init_client<'b>(
        &mut self,
        rng: &mut Rand,
        out: &'b mut [u8; HYBRID_MAX],
    ) -> Result<&'b [u8]> {
        debug_assert!(self.secret.is_none());
        // C_INIT = C_PK2 || C_PK1.  C_PK2 pq kem, C_PK1 ecdh
        let out = &mut out[..K::PUBLIC_SIZE + X25519_SIZE];
        let (pq, ec) = out.split_at_mut(K::PUBLIC_SIZE);
        K::make(rng, &mut self.secret, pq)?;
        ec.copy_from_slice(self.ecdh.pubkey());
        Ok(out)
    }

    /// Encapsulates a secret for a sent kexdhreply, writes S_REPLY and
    /// derives the shared secret KexOutput.
    fn secret_encap_server<'b>(
        &mut self,
        c_init: &[u8],
        kex_hash: &mut KexHash,
        rng: &mut Rand,
        out: &'b mut [u8; HYBRID_MAX],
    ) -> Result<(KexOutput, &'b [u8])> {
        let (pq_in, ec_in) = Self::split(c_init, K::PUBLIC_SIZE)?;

        // S_REPLY = S_CT2 || S_PK1.  S_CT2 pq kem, S_PK1 ecdh
        let out = &mut out[..K::CIPHERTEXT_SIZE + X25519_SIZE];
        let (pq, ec) = out.split_at_mut(K::CIPHERTEXT_SIZE);
        let mut pq_secret = Zeroizing::new([0u8; 32]);
        K::encapsulate(rng, pq_in, pq, &mut pq_secret)?;
        ec.copy_from_slice(self.ecdh.pubkey());

        kex_hash.hash_pubkeys(c_init, out)?;
        Ok((self.derive_secret(&pq_secret, ec_in, kex_hash)?, out))
    }

    fn secret_decap_client(
        &mut self,
        s_reply: &[u8],
        kex_hash: &mut KexHash,
    ) -> Result<KexOutput> {
        // S_REPLY = S_CT2 || S_PK1.  S_CT2 pq kem, S_PK1 ecdh
        let (pq_in, ec_in) = Self::split(s_reply, K::CIPHERTEXT_SIZE)?;

        // Used where it is, since some are large
        let secret = self.secret.as_ref().trap()?;
        let mut pq_secret = Zeroizing::new([0u8; 32]);
        let mut c_init = [0u8; HYBRID_MAX];
        let c_init = &mut c_init[..K::PUBLIC_SIZE + X25519_SIZE];
        let (pq, ec) = c_init.split_at_mut(K::PUBLIC_SIZE);
        let r = K::open(secret, pq_in, pq, &mut pq_secret);
        // Only once, and wiped
        self.secret = None;
        r?;
        ec.copy_from_slice(self.ecdh.pubkey());

        kex_hash.hash_pubkeys(c_init, s_reply)?;
        self.derive_secret(&pq_secret, ec_in, kex_hash)
    }

    // common code to derive a hybrid secret. the PQ KEM shared secret is already established,
    // this derives the ecdh shared secret and combines them.
    fn derive_secret(
        &mut self,
        pq_secret: &[u8; 32],
        ecdh_theirs: &[u8],
        kex_hash: &mut KexHash,
    ) -> Result<KexOutput> {
        let ec_secret = self.ecdh.raw_secret(ecdh_theirs)?;
        // K = HASH(K_PQ || K_CL)
        let mut combiner = kex_hash.hash_ctx.fresh();
        combiner.digest_update(pq_secret);
        combiner.digest_update(ec_secret.as_bytes());
        let mut k = Zeroizing::new([0u8; Hash::MAX]);
        let k = combiner.finish(&mut k);
        Ok(KexOutput::new(KexKey::String(k), kex_hash))
    }
}

/// Overwrites what the large functions of a [`Kem`] left on the stack
///
/// Call it from the same function as those. `N` is a little less than they
/// need themselves, so that it costs no stack.
#[allow(dead_code)]
#[inline(never)]
fn scrub<const N: usize>() {
    let mut stack = [0u32; N];
    stack.zeroize();
    core::hint::black_box(&stack);
}

#[cfg(feature = "mlkem")]
mod mlkem {
    use super::*;

    type Dk = DecapsulationKey<MlKem768>;

    /// Words that are wiped, see [`scrub()`]
    const STACK: usize = 31 * 1024 / 4;

    pub struct MlKem;

    const _CHECK0: () =
        assert!(MlKem::PUBLIC_SIZE == size_of::<Key<EncapsulationKey<MlKem768>>>());
    const _CHECK1: () =
        assert!(MlKem::CIPHERTEXT_SIZE == size_of::<Ciphertext<MlKem768>>());

    /// 64 bytes from which the key is made again when the reply is there: that
    /// is quicker than it is large
    #[derive(ZeroizeOnDrop)]
    pub struct Secret(Seed);

    impl Kem for MlKem {
        // Literals for readability, checked above.
        const PUBLIC_SIZE: usize = 1184;
        const CIPHERTEXT_SIZE: usize = 1088;
        type Secret = Secret;

        fn make(
            rng: &mut Rand,
            secret: &mut Option<Secret>,
            public: &mut [u8],
        ) -> Result<()> {
            let secret = secret.insert(Secret(Seed::default()));
            rng.fill(&mut secret.0)?;
            write_public(&secret.0, public);
            scrub::<STACK>();
            Ok(())
        }

        fn open(
            secret: &Secret,
            ct: &[u8],
            public: &mut [u8],
            shared: &mut [u8; 32],
        ) -> Result<()> {
            let ct = ct.try_into().map_err(|_| error::BadKex.build())?;
            decapsulate(&secret.0, ct, public, shared);
            scrub::<STACK>();
            Ok(())
        }

        fn encapsulate(
            rng: &mut Rand,
            public: &[u8],
            ct: &mut [u8],
            shared: &mut [u8; 32],
        ) -> Result<()> {
            // The check of FIPS 203 section 7.2 that RFC10042 demands
            let ek = public.try_into().map_err(|_| error::BadKex.build())?;
            let ek = EncapsulationKey::<MlKem768>::new(ek)
                .map_err(|_| error::BadKex.build())?;
            let mut m = B32::default();
            rng.fill(&mut m)?;
            let (c, mut k) = ek.encapsulate_deterministic(&m);
            ct.copy_from_slice(&c);
            shared.copy_from_slice(&k);
            k.zeroize();
            m.zeroize();
            Ok(())
        }
    }

    #[inline(never)]
    fn expand(seed: &Seed) -> Dk {
        Dk::from_seed(*seed)
    }

    #[inline(never)]
    fn write(dk: &Dk, out: &mut [u8]) {
        out.copy_from_slice(&dk.encapsulation_key().to_bytes());
    }

    #[inline(never)]
    fn reveal(dk: &Dk, ct: &Ciphertext<MlKem768>, shared: &mut [u8; 32]) {
        let mut k: SharedKey = dk.decapsulate(ct);
        shared.copy_from_slice(&k);
        k.zeroize();
    }

    #[inline(never)]
    fn write_public(seed: &Seed, out: &mut [u8]) {
        write(&expand(seed), out)
    }

    #[inline(never)]
    fn decapsulate(
        seed: &Seed,
        ct: &Ciphertext<MlKem768>,
        public: &mut [u8],
        shared: &mut [u8; 32],
    ) {
        let dk = expand(seed);
        write(&dk, public);
        reveal(&dk, ct, shared);
    }
}

#[cfg(feature = "sntrup761")]
mod sntrup {
    use super::*;
    use ::sntrup761::{
        CIPHERTEXT_SIZE, Ciphertext, DecapsulationKey, EncapsulationKey,
        PUBLIC_KEY_SIZE, generate_key_from_seed,
    };

    /// Words that are wiped, see [`scrub()`]
    const STACK: usize = 19 * 1024 / 4;

    pub struct Sntrup;

    impl Kem for Sntrup {
        const PUBLIC_SIZE: usize = PUBLIC_KEY_SIZE;
        const CIPHERTEXT_SIZE: usize = CIPHERTEXT_SIZE;
        /// Not only a seed: to make this key takes a hundred times as long as
        /// to use it
        type Secret = DecapsulationKey;

        fn make(
            rng: &mut Rand,
            secret: &mut Option<DecapsulationKey>,
            public: &mut [u8],
        ) -> Result<()> {
            let mut seed = Zeroizing::new([0u8; 32]);
            rng.fill(seed.as_mut())?;
            generate(&seed, secret, public);
            scrub::<STACK>();
            Ok(())
        }

        fn open(
            secret: &DecapsulationKey,
            ct: &[u8],
            public: &mut [u8],
            shared: &mut [u8; 32],
        ) -> Result<()> {
            let ct = Ciphertext::try_from(ct).map_err(|_| error::BadKex.build())?;
            decapsulate(secret, &ct, shared);
            scrub::<STACK>();
            public.copy_from_slice(EncapsulationKey::from(secret).as_ref());
            Ok(())
        }

        fn encapsulate(
            rng: &mut Rand,
            public: &[u8],
            ct: &mut [u8],
            shared: &mut [u8; 32],
        ) -> Result<()> {
            let ek = EncapsulationKey::try_from(public)
                .map_err(|_| error::BadKex.build())?;
            let mut seed = Zeroizing::new([0u8; 32]);
            rng.fill(seed.as_mut())?;
            let (c, k) = ek.encapsulate_deterministic(*seed);
            ct.copy_from_slice(c.as_ref());
            shared.copy_from_slice(k.as_ref());
            Ok(())
        }
    }

    #[inline(never)]
    fn generate(
        seed: &[u8; 32],
        secret: &mut Option<DecapsulationKey>,
        public: &mut [u8],
    ) {
        let (ek, dk) = generate_key_from_seed(*seed);
        public.copy_from_slice(ek.as_ref());
        *secret = Some(dk);
    }

    #[inline(never)]
    fn decapsulate(dk: &DecapsulationKey, ct: &Ciphertext, shared: &mut [u8; 32]) {
        shared.copy_from_slice(dk.decapsulate(ct).as_ref());
    }
}

#[cfg(test)]
mod tests {
    use crate::encrypt::{self, KeyState, KeysRecv, KeysSend, SSH_PAYLOAD_START};
    use crate::event::CliEventId;
    use crate::ident::RemoteVersion;
    use crate::kex;
    use crate::kex::*;
    use crate::packets::Packet;
    use crate::sunsetlog::init_test_log;
    use std::collections::VecDeque;

    // TODO:
    // - test algo negotiation

    #[test]
    fn test_name_match() {
        // check that the from_name() functions are complete
        for k in kex::fixed_options_kex.iter() {
            kex::SharedSecret::from_name(k, &mut Rand::default()).unwrap();
        }
        for k in kex::fixed_options_hostsig.iter() {
            sign::SigType::from_name(k).unwrap();
        }
        for k in kex::fixed_options_cipher.iter() {
            encrypt::Cipher::from_name(k).unwrap();
        }
        for k in kex::fixed_options_mac.iter() {
            encrypt::Integ::from_name(k).unwrap();
        }
    }

    #[cfg(any(feature = "mlkem", feature = "sntrup761"))]
    fn hybrid_wrong_input<K: Kem>() {
        let rng = &mut Rand::default();
        let hash = || KexHash { hash_ctx: Hash::Sha256(Sha256::new()) };
        let mut c_init = [0u8; HYBRID_MAX];
        let mut reply = [0u8; HYBRID_MAX];
        let mut cli = Hybrid::<K>::new(rng).unwrap();
        let c_init = cli.init_client(rng, &mut c_init).unwrap();
        let encap = |c_init: &[u8], out: &mut [u8; HYBRID_MAX]| {
            let rng = &mut Rand::default();
            let mut serv = Hybrid::<K>::new(rng).unwrap();
            let r = serv.secret_encap_server(c_init, &mut hash(), rng, out);
            r.map(|(o, b)| (o, b.len()))
        };

        // Wrong lengths of C_INIT
        let long = [c_init, &[0]].concat();
        for l in [0, 31, 32, c_init.len() - 32, c_init.len() - 1, long.len()] {
            let r = encap(&long[..l], &mut reply);
            assert!(matches!(r, Err(Error::BadKex)), "{l}");
        }
        let (serv_out, l) = encap(c_init, &mut reply).unwrap();
        let good = reply[..l].to_vec();

        // Wrong lengths of S_REPLY, and an X25519 key of small order. Each
        // needs a new client, a secret is only used once.
        let mut zero = good.clone();
        zero[l - 32..].fill(0);
        let long = [&good[..], &[0]].concat();
        let short = [0, 31, 32, l - 32, l - 1].map(|n| &good[..n]);
        for b in short.into_iter().chain([&long[..], &zero[..]]) {
            let mut cli = Hybrid::<K>::new(rng).unwrap();
            cli.init_client(rng, &mut [0u8; HYBRID_MAX]).unwrap();
            let r = cli.secret_decap_client(b, &mut hash());
            assert!(matches!(r, Err(Error::BadKex)), "{}", b.len());
        }

        // A damaged ciphertext gives a hash that the host has not signed
        let again = |c: &mut Hybrid<K>, b: &[u8]| {
            c.secret_decap_client(b, &mut hash()).unwrap().h
        };
        assert_eq!(again(&mut cli, &good), serv_out.h);
        assert!(cli.secret.is_none());
        let mut cli = Hybrid::<K>::new(rng).unwrap();
        let mut c_init = [0u8; HYBRID_MAX];
        let c_init = cli.init_client(rng, &mut c_init).unwrap();
        let (serv_out, l) = encap(c_init, &mut reply).unwrap();
        reply[100] ^= 1;
        assert_ne!(again(&mut cli, &reply[..l]), serv_out.h);
    }

    #[test]
    #[cfg(feature = "mlkem")]
    fn mlkem_wrong_input() {
        hybrid_wrong_input::<mlkem::MlKem>();

        // Coefficients of the public key that are too large, FIPS 203 section
        // 7.2
        let rng = &mut Rand::default();
        let (mut ct, mut k) = ([0u8; 1088], [0u8; 32]);
        let r = mlkem::MlKem::encapsulate(rng, &[0xff; 1184], &mut ct, &mut k);
        assert!(matches!(r, Err(Error::BadKex)));
    }

    #[test]
    #[cfg(feature = "sntrup761")]
    fn sntrup_wrong_input() {
        hybrid_wrong_input::<sntrup::Sntrup>();
    }

    // Unknown names fail. This is easy to hit if the names of from_name()
    // match statements are mistyped or aren't imported.
    // These are separate tests because they trigger `Error::bug()` which
    // is an explicit panic in debug builds.
    #[test]
    #[should_panic]
    fn test_unknown_kex() {
        kex::SharedSecret::from_name("bad", &mut Rand::default()).unwrap();
    }
    #[test]
    #[should_panic]
    fn test_unknown_sig() {
        sign::SigType::from_name("bad").unwrap();
    }
    #[test]
    #[should_panic]
    fn test_unknown_cipher() {
        encrypt::Cipher::from_name("bad").unwrap();
    }
    #[test]
    #[should_panic]
    fn test_unknown_integ() {
        encrypt::Integ::from_name("bad").unwrap();
    }

    /// Round trip a `Packet`
    fn _reencode<'a>(out_buf: &'a mut [u8], p: Packet) -> Packet<'a> {
        let ctx = Default::default();
        let l = sshwire::write_ssh(out_buf, &p).unwrap();
        sshwire::packet_from_bytes(&out_buf[..l], &ctx).unwrap()
    }

    /// A debug fixture to capture output then deserialize it.
    /// Leaks lots.
    struct TrafCatcher {
        traf_out: traffic::TrafOut<'static>,
        traf_in: traffic::TrafIn<'static>,
        keys: encrypt::KeyState,
        rv: RemoteVersion,

        buf: VecDeque<u8>,
    }

    // Round trips packets through TrafOut/TrafIn, allowing
    // to capture sent packets.
    // This leaks vectors rather than dealing with borrowed Packets
    impl TrafCatcher {
        fn new() -> Self {
            let traf_in =
                traffic::TrafIn::new(vec![0u8; config::SSH_MAX_PACKET].leak());
            let mut rv = RemoteVersion::new(false);
            rv.consume(b"SSH-2.0-thing\r\n").unwrap();
            rv.version().unwrap();

            Self {
                traf_out: traffic::TrafOut::new(
                    vec![0u8; config::SSH_MAX_PACKET].leak(),
                ),
                traf_in,
                keys: encrypt::KeyState::new_cleartext(),
                rv,
                buf: VecDeque::new(),
            }
        }

        fn sender<'f>(&'f mut self) -> traffic::TrafSend<'f, 'static> {
            self.traf_out.sender(&mut self.keys)
        }

        // Returns Some(packet), or None if empty
        fn next(&mut self) -> Option<Packet<'static>> {
            // get output
            let b = self.traf_out.output_buf();

            self.buf.extend(b.iter());
            let l = b.len();
            self.traf_out.consume_output(l);
            let b = self.buf.make_contiguous();

            self.traf_in.done_payload();
            let l = self.traf_in.input(&mut self.keys, &mut self.rv, b).unwrap();
            self.buf.drain(..l);

            self.traf_in.payload().map(|(payload, _seq)| {
                let payload = Vec::from(payload).leak();
                sshwire::packet_from_bytes(payload, &Default::default()).unwrap()
            })
        }
    }

    // other things to test:
    // - first_follows, and kexguess2
    // - kex rejection. is in conn though.

    #[test]
    fn zero_x25519() {
        // Points of small order, the shared secret is zero
        for theirs in [0, 1] {
            let mut p = [0; 32];
            p[0] = theirs;
            let mut k = KexCurve25519::new(&mut Rand::default()).unwrap();
            assert!(matches!(k.raw_secret(&p), Err(Error::BadKex)));
        }
    }

    #[test]
    fn test_each_kex() {
        for name in fixed_options_kex {
            test_kex_allow(name, SSH_NAME_ED25519, crate::KeyType::Ed25519);
        }
    }

    #[cfg(feature = "ecdsa256")]
    #[test]
    fn test_p256_hostkey() {
        for name in fixed_options_kex {
            test_kex_allow(name, SSH_NAME_ECDSA256, crate::KeyType::ECDSA256);
        }
    }

    #[cfg(feature = "mldsa87")]
    #[test]
    fn test_mldsa87_hostkey() {
        for name in fixed_options_kex {
            test_kex_allow(name, SSH_NAME_MLDSA87_P384, crate::KeyType::MLDSA87P384);
        }
    }

    fn test_kex_allow(
        chosen_kex: &'static str,
        chosen_hostsig: &'static str,
        key_type: crate::KeyType,
    ) {
        // #![allow(unused)]
        init_test_log();
        let mut cli_conf = kex::AlgoConfig::new(true);
        let serv_conf = kex::AlgoConfig::new(false);

        // Use the tested kex algorithm
        cli_conf.kexs = LocalNames::new();
        cli_conf.kexs.0.push(chosen_kex).unwrap();
        cli_conf.hostsig = LocalNames::new();
        cli_conf.hostsig.0.push(chosen_hostsig).unwrap();

        // needs to be hardcoded because that's what we send.
        let mut s = Vec::from(crate::ident::OUR_VERSION);
        s.extend_from_slice(b"\r\n");
        let mut version = RemoteVersion::new(true);
        version.consume(s.as_slice()).unwrap();

        let keys = [crate::SignKey::generate(key_type, None).unwrap()];
        let keys: Vec<&SignKey> = keys.iter().collect();

        let mut ts = TrafCatcher::new();
        let mut tc = TrafCatcher::new();

        let mut cli = kex::Kex::new();
        let mut serv = kex::Kex::new();

        serv.start_kexinit(&mut ts.sender());
        serv.progress(&serv_conf, &mut ts.sender()).unwrap();
        cli.start_kexinit(&mut tc.sender());
        cli.progress(&cli_conf, &mut tc.sender()).unwrap();
        assert!(matches!(serv, Kex::KexInit { .. }));
        assert!(matches!(cli, Kex::KexInit { .. }));

        let cli_init = tc.next().unwrap();
        let cli_init = if let Packet::KexInit(k) = cli_init { k } else { panic!() };
        assert!(tc.next().is_none());
        let serv_init = ts.next().unwrap();
        let serv_init =
            if let Packet::KexInit(k) = serv_init { k } else { panic!() };
        assert!(ts.next().is_none());

        serv.handle_kexinit(cli_init, &serv_conf, &version, true, &mut ts.sender())
            .unwrap();
        cli.handle_kexinit(serv_init, &cli_conf, &version, true, &mut tc.sender())
            .unwrap();

        let cli_dhinit = tc.next().unwrap();
        let cli_dhinit =
            if let Packet::KexDHInit(k) = cli_dhinit { k } else { panic!() };
        assert!(tc.next().is_none());

        assert!(ts.next().is_none());

        let sess_id = SessId::from_slice(&Sha256::digest(b"some sessid")).unwrap();
        let mut sess_id = Some(sess_id);

        let ev = serv.handle_kexdhinit().unwrap();
        assert!(matches!(ev, DispatchEvent::ServEvent(ServEventId::Hostkeys)));
        serv.resume_kexdhinit(
            &cli_dhinit,
            true,
            keys.as_slice(),
            &mut sess_id,
            &mut ts.sender(),
        )
        .unwrap();
        let serv_dhrep = ts.next().unwrap();
        let serv_dhrep =
            if let Packet::KexDHReply(k) = serv_dhrep { k } else { panic!() };
        assert!(matches!(ts.next().unwrap(), Packet::NewKeys(_)));

        let s = &mut tc.sender();
        let ev = cli.handle_kexdhreply().unwrap();
        assert!(matches!(ev, DispatchEvent::CliEvent(CliEventId::Hostkey)));
        cli.resume_kexdhreply(&serv_dhrep, &mut sess_id, s).unwrap();
        assert!(matches!(tc.next().unwrap(), Packet::NewKeys(_)));
        assert!(tc.next().is_none());

        let (cout, calgos) = if let Kex::NewKeys { output, algos } = cli {
            (output, algos)
        } else {
            panic!();
        };
        let (sout, salgos) = if let Kex::NewKeys { output, algos } = serv {
            (output, algos)
        } else {
            panic!();
        };

        // output hash matches
        assert_eq!(cout.h, sout.h);

        // roundtrip with the derived keys
        let sess_id = &sess_id.unwrap();

        let mut skeys = crate::encrypt::KeyState::new_cleartext();
        let enc = KeysSend::new(&sout, sess_id, &salgos);
        let dec = KeysRecv::new(&sout, sess_id, &salgos);
        skeys.rekey_send(enc);
        skeys.rekey_recv(dec);

        let mut ckeys = crate::encrypt::KeyState::new_cleartext();
        let enc = KeysSend::new(&cout, sess_id, &calgos);
        let dec = KeysRecv::new(&cout, sess_id, &calgos);
        ckeys.rekey_send(enc);
        ckeys.rekey_recv(dec);

        roundtrip(b"this", &mut skeys, &mut ckeys);
        roundtrip(&[13u8; 50], &mut ckeys, &mut skeys);
    }

    fn roundtrip(payload: &[u8], enc: &mut KeyState, dec: &mut KeyState) {
        let mut b = vec![0; SSH_PAYLOAD_START];
        b.extend_from_slice(payload);
        b.resize(100, 0);

        let l = enc.encrypt(payload.len(), &mut b, &mut Rand::default()).unwrap();
        let l_dec = dec.decrypt_first_block(&mut b).unwrap();
        assert_eq!(l, l_dec);
        b.resize(l_dec, 0u8);
        let l = dec.decrypt(&mut b).unwrap();
        let dec_payload = &b[SSH_PAYLOAD_START..SSH_PAYLOAD_START + l];
        assert_eq!(payload, dec_payload);
    }
}
