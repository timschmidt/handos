//! The cryptography for rustls, from the RustCrypto and dalek crates that the
//! rest of HandOS uses already. rustls has the protocol and the checks of the
//! certificates; here are only the primitives it asks for.
//!
//! What it offers: key exchange with X25519 and ML-KEM-768 together, against
//! quantum computers, and with X25519 or P-256 alone for servers without that;
//! AES-GCM and ChaCha20; signatures with ECDSA (P-256, P-384), RSA from 2048 to
//! 4096 bits, Ed25519. No RSA key exchange, no CBC, no SHA-1.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use aes_gcm::aead::AeadInOut;
use aes_gcm::{Aes128Gcm, Aes256Gcm, KeyInit};
use chacha20poly1305::ChaCha20Poly1305;
use hmac::{Hmac, Mac};
use ml_kem::kem::{Decapsulate, KeyExport};
use ml_kem::ml_kem_768::Ciphertext;
use ml_kem::{DecapsulationKey, MlKem768};
use p256::ecdsa::signature::hazmat::PrehashVerifier;
use rustls::crypto::cipher::{
    self, AeadKey, InboundOpaqueMessage, InboundPlainMessage, Iv, KeyBlockShape, MessageDecrypter, MessageEncrypter,
    Nonce, OutboundOpaqueMessage, OutboundPlainMessage, PrefixedPayload, Tls12AeadAlgorithm, Tls13AeadAlgorithm,
    UnsupportedOperationError,
};
use rustls::crypto::{
    ActiveKeyExchange, CipherSuiteCommon, CryptoProvider, GetRandomFailed, KeyExchangeAlgorithm, KeyProvider,
    SecureRandom, SharedSecret, SupportedKxGroup, WebPkiSupportedAlgorithms, hash, hmac as tls_hmac, tls12, tls13,
};
use rustls::pki_types::{AlgorithmIdentifier, InvalidSignature, PrivateKeyDer, SignatureVerificationAlgorithm, alg_id};
use rustls::sign::SigningKey;
use rustls::{
    CipherSuite, ConnectionTrafficSecrets, ContentType, Error, NamedGroup, PeerMisbehaved, ProtocolVersion,
    SignatureScheme, SupportedCipherSuite, Tls12CipherSuite, Tls13CipherSuite,
};
use sha2::{Digest, Sha256, Sha384, Sha512};
use zeroize::Zeroizing;

use super::Entropy;

/// The source of random numbers in the shapes that rustls wants. It holds the
/// key exchanges too, because each needs random numbers of its own.
pub(super) struct Randomness {
    source: &'static dyn Entropy,
    hybrid: Exchange,
    x25519: Exchange,
    p256: Exchange,
}

#[derive(Clone, Copy)]
struct Exchange {
    source: &'static dyn Entropy,
    group: NamedGroup,
}

impl Randomness {
    pub(super) const fn new(source: &'static dyn Entropy) -> Self {
        Self {
            source,
            hybrid: Exchange { source, group: NamedGroup::X25519MLKEM768 },
            x25519: Exchange { source, group: NamedGroup::X25519 },
            p256: Exchange { source, group: NamedGroup::secp256r1 },
        }
    }

    pub(super) fn provider(&'static self) -> CryptoProvider {
        CryptoProvider {
            cipher_suites: SUITES.to_vec(),
            // The first comes first for the server too. rustls sends shares for
            // the first two, so only a server that wants P-256 must ask again.
            kx_groups: alloc::vec![&self.hybrid as &dyn SupportedKxGroup, &self.x25519, &self.p256],
            signature_verification_algorithms: SIGNATURES,
            secure_random: self,
            key_provider: &NoKeys,
        }
    }
}

impl fmt::Debug for Randomness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Randomness")
    }
}

impl SecureRandom for Randomness {
    fn fill(&self, out: &mut [u8]) -> Result<(), GetRandomFailed> {
        self.source.fill(out).map_err(|_| GetRandomFailed)
    }
}

/// We never show a certificate of our own.
#[derive(Debug)]
struct NoKeys;

impl KeyProvider for NoKeys {
    fn load_private_key(&self, _: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, Error> {
        Err(Error::General("no client keys".into()))
    }
}

// Key exchange.

impl fmt::Debug for Exchange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.group.fmt(f)
    }
}

impl SupportedKxGroup for Exchange {
    fn name(&self) -> NamedGroup {
        self.group
    }

    /// The hybrid group exists in TLS 1.3 only.
    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        self.group != NamedGroup::X25519MLKEM768 || version == ProtocolVersion::TLSv1_3
    }

    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let mut seed = Zeroizing::new([0; 32]);
        let mut fill = || self.source.fill(&mut *seed).map_err(|_| Error::from(GetRandomFailed)).map(|()| *seed);
        if self.group == NamedGroup::X25519MLKEM768 {
            let mut both = Box::new(Hybrid { x25519: X25519::new(fill()?), seed: [0; 64].into(), public: [0; _] });
            self.source.fill(&mut *both.seed).map_err(|_| Error::from(GetRandomFailed))?;
            both.publish();
            return Ok(both);
        }
        if self.group == NamedGroup::X25519 {
            return Ok(Box::new(X25519::new(fill()?)));
        }
        // Nearly every number of 256 bits is a key; a source that gives none
        // in some tries is broken.
        for _ in 0..8 {
            if let Ok(secret) = p256::SecretKey::from_slice(&fill()?) {
                let point = p256::elliptic_curve::sec1::ToSec1Point::to_sec1_point(&secret.public_key(), false);
                let public = point.as_bytes().try_into().map_err(|_| Error::from(GetRandomFailed))?;
                return Ok(Box::new(P256 { secret, public }));
            }
        }
        Err(GetRandomFailed.into())
    }
}

struct X25519 {
    secret: x25519_dalek::StaticSecret,
    public: [u8; 32],
}

impl X25519 {
    fn new(secret: [u8; 32]) -> Self {
        let secret = x25519_dalek::StaticSecret::from(secret);
        let public = x25519_dalek::PublicKey::from(&secret).to_bytes();
        Self { secret, public }
    }

    fn agree(&self, peer: &[u8]) -> Result<x25519_dalek::SharedSecret, Error> {
        let peer: [u8; 32] = peer.try_into().map_err(|_| bad_share())?;
        let shared = self.secret.diffie_hellman(&peer.into());
        // A peer's key of small order gives a secret that everybody knows.
        if shared.was_contributory() { Ok(shared) } else { Err(bad_share()) }
    }
}

fn bad_share() -> Error {
    PeerMisbehaved::InvalidKeyShare.into()
}

impl ActiveKeyExchange for X25519 {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        Ok(self.agree(peer)?.as_bytes()[..].into())
    }
    fn pub_key(&self) -> &[u8] {
        &self.public
    }
    fn group(&self) -> NamedGroup {
        NamedGroup::X25519
    }
}

/// ML-KEM-768: the key that we send, and what the server makes of it.
const KEM_KEY: usize = 1184;
const KEM_CIPHER: usize = 1088;

/// X25519MLKEM768 of RFC 10024: whoever wants the secret must break both. In
/// the shares and in the secret ML-KEM comes first, unlike in the name.
struct Hybrid {
    x25519: X25519,
    /// The key of ML-KEM is made from it a second time when the answer is
    /// there. The key itself has several KB, and the heap is short.
    seed: Zeroizing<[u8; 64]>,
    public: [u8; KEM_KEY + 32],
}

impl Hybrid {
    fn publish(&mut self) {
        let (kem, x25519) = self.public.split_at_mut(KEM_KEY);
        kem_public(&self.seed, kem);
        x25519.copy_from_slice(&self.x25519.public);
    }
}

// On the device making a key takes 28 KB of stack and using it 25, so neither
// may lie in the frame of the other, nor in that of a caller.

#[inline(never)]
fn kem_key(seed: &[u8; 64]) -> DecapsulationKey<MlKem768> {
    DecapsulationKey::from_seed((*seed).into())
}

#[inline(never)]
fn kem_open(key: &DecapsulationKey<MlKem768>, cipher: &Ciphertext, out: &mut [u8]) {
    out.copy_from_slice(&Zeroizing::new(key.decapsulate(cipher)));
}

#[inline(never)]
fn kem_public(seed: &[u8; 64], out: &mut [u8]) {
    out.copy_from_slice(&kem_key(seed).encapsulation_key().to_bytes());
}

/// `None` for a wrong length. A cipher that was altered gives another secret
/// and no error, as FIPS 203 wants it; the handshake fails after that.
#[inline(never)]
fn kem_secret(seed: &[u8; 64], cipher: &[u8], out: &mut [u8]) -> Option<()> {
    let cipher = cipher.try_into().ok()?;
    kem_open(&kem_key(seed), cipher, out);
    Some(())
}

impl ActiveKeyExchange for Hybrid {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        if peer.len() != KEM_CIPHER + 32 {
            return Err(bad_share());
        }
        let (cipher, x25519) = peer.split_at(KEM_CIPHER);
        let mut secret = Zeroizing::new([0; 64]);
        let (first, second) = secret.split_at_mut(32);
        second.copy_from_slice(self.x25519.agree(x25519)?.as_bytes());
        kem_secret(&self.seed, cipher, first).ok_or_else(bad_share)?;
        Ok(secret[..].into())
    }
    /// The half that older servers know goes along as a share of its own, so
    /// that they need not ask for it. RFC 9954, 3.2, allows the same key twice.
    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        Some((NamedGroup::X25519, &self.x25519.public))
    }
    fn complete_hybrid_component(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        Ok(self.x25519.agree(peer)?.as_bytes()[..].into())
    }
    fn pub_key(&self) -> &[u8] {
        &self.public
    }
    fn group(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }
}

struct P256 {
    secret: p256::SecretKey,
    public: [u8; 65],
}

impl ActiveKeyExchange for P256 {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        // TLS allows only the uncompressed form.
        if peer.first() != Some(&4) {
            return Err(bad_share());
        }
        let peer = p256::PublicKey::from_sec1_bytes(peer).map_err(|_| bad_share())?;
        let shared = p256::ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), peer.as_affine());
        Ok(shared.raw_secret_bytes()[..].into())
    }
    fn pub_key(&self) -> &[u8] {
        &self.public
    }
    fn group(&self) -> NamedGroup {
        NamedGroup::secp256r1
    }
}

// Hashes.

macro_rules! hashes {
    ($name:ident, $hash:ty, $len:literal) => {
        struct $name;

        impl hash::Hash for $name {
            fn start(&self) -> Box<dyn hash::Context> {
                Box::new(Running(<$hash>::new()))
            }
            fn hash(&self, data: &[u8]) -> hash::Output {
                hash::Output::new(&<$hash>::digest(data))
            }
            fn output_len(&self) -> usize {
                $len
            }
            fn algorithm(&self) -> hash::HashAlgorithm {
                hash::HashAlgorithm::$name
            }
        }

        impl hash::Context for Running<$hash> {
            fn fork_finish(&self) -> hash::Output {
                hash::Output::new(&self.0.clone().finalize())
            }
            fn fork(&self) -> Box<dyn hash::Context> {
                Box::new(Running(self.0.clone()))
            }
            fn finish(self: Box<Self>) -> hash::Output {
                hash::Output::new(&self.0.finalize())
            }
            fn update(&mut self, data: &[u8]) {
                self.0.update(data);
            }
        }

        impl tls_hmac::Hmac for $name {
            fn with_key(&self, key: &[u8]) -> Box<dyn tls_hmac::Key> {
                // A key of any length is taken; the empty one stands for an
                // error that cannot happen.
                let mac =
                    Hmac::<$hash>::new_from_slice(key).unwrap_or_else(|_| Hmac::<$hash>::new(&Default::default()));
                Box::new(Running(mac))
            }
            fn hash_output_len(&self) -> usize {
                $len
            }
        }

        impl tls_hmac::Key for Running<Hmac<$hash>> {
            fn sign_concat(&self, first: &[u8], middle: &[&[u8]], last: &[u8]) -> tls_hmac::Tag {
                let mut mac = self.0.clone();
                mac.update(first);
                middle.iter().for_each(|m| mac.update(m));
                mac.update(last);
                tls_hmac::Tag::new(&mac.finalize().into_bytes())
            }
            fn tag_len(&self) -> usize {
                $len
            }
        }
    };
}

struct Running<T>(T);
hashes!(SHA256, Sha256, 32);
hashes!(SHA384, Sha384, 48);

// Ciphers. All three have a nonce of 12 bytes and a tag of 16.

const TAG: usize = 16;
/// The part of the nonce that TLS 1.2 sends with each AES-GCM record.
const EXPLICIT: usize = 8;

/// `None` for a wrong length of the key, which rustls never gives.
fn seal<A: AeadInOut + KeyInit>(
    cipher: &Option<A>,
    nonce: &[u8; 12],
    aad: &[u8],
    text: &mut [u8],
) -> Option<[u8; TAG]> {
    let nonce = nonce.as_slice().try_into().ok()?;
    let tag = cipher.as_ref()?.encrypt_inout_detached(nonce, aad, text.into()).ok()?;
    tag.as_slice().try_into().ok()
}

fn open<A: AeadInOut + KeyInit>(cipher: &Option<A>, nonce: &[u8; 12], aad: &[u8], text: &mut [u8]) -> Option<usize> {
    let (text, tag) = text.split_last_chunk_mut::<TAG>()?;
    let nonce = nonce.as_slice().try_into().ok()?;
    let tag = tag.as_slice().try_into().ok()?;
    cipher.as_ref()?.decrypt_inout_detached(nonce, aad, (&mut *text).into(), tag).ok()?;
    Some(text.len())
}

struct Tls13<A>(Option<A>, Iv);

impl<A: AeadInOut + KeyInit + Send + Sync> MessageEncrypter for Tls13<A> {
    fn encrypt(&mut self, m: OutboundPlainMessage<'_>, seq: u64) -> Result<OutboundOpaqueMessage, Error> {
        let len = self.encrypted_payload_len(m.payload.len());
        let mut out = PrefixedPayload::with_capacity(len);
        out.extend_from_chunks(&m.payload);
        out.extend_from_slice(&m.typ.to_array());
        let tag = seal(&self.0, &Nonce::new(&self.1, seq).0, &cipher::make_tls13_aad(len), out.as_mut());
        out.extend_from_slice(&tag.ok_or(Error::EncryptError)?);
        Ok(OutboundOpaqueMessage::new(ContentType::ApplicationData, ProtocolVersion::TLSv1_2, out))
    }
    fn encrypted_payload_len(&self, len: usize) -> usize {
        len + 1 + TAG
    }
}

impl<A: AeadInOut + KeyInit + Send + Sync> MessageDecrypter for Tls13<A> {
    fn decrypt<'a>(&mut self, mut m: InboundOpaqueMessage<'a>, seq: u64) -> Result<InboundPlainMessage<'a>, Error> {
        let aad = cipher::make_tls13_aad(m.payload.len());
        let len = open(&self.0, &Nonce::new(&self.1, seq).0, &aad, &mut m.payload).ok_or(Error::DecryptError)?;
        m.payload.truncate(len);
        m.into_tls13_unpadded_message()
    }
}

/// `sent` bytes of the nonce travel with the record.
struct Tls12<A> {
    cipher: Option<A>,
    iv: [u8; 12],
    sent: usize,
}

impl<A: AeadInOut + KeyInit + Send + Sync> MessageEncrypter for Tls12<A> {
    fn encrypt(&mut self, m: OutboundPlainMessage<'_>, seq: u64) -> Result<OutboundOpaqueMessage, Error> {
        let mut out = PrefixedPayload::with_capacity(self.encrypted_payload_len(m.payload.len()));
        let nonce = Nonce::new(&self.iv.into(), seq).0;
        out.extend_from_slice(&nonce[12 - self.sent..]);
        out.extend_from_chunks(&m.payload);
        let aad = cipher::make_tls12_aad(seq, m.typ, m.version, m.payload.len());
        let tag = out.as_mut().get_mut(self.sent..).and_then(|text| seal(&self.cipher, &nonce, &aad, text));
        out.extend_from_slice(&tag.ok_or(Error::EncryptError)?);
        Ok(OutboundOpaqueMessage::new(m.typ, m.version, out))
    }
    fn encrypted_payload_len(&self, len: usize) -> usize {
        self.sent + len + TAG
    }
}

impl<A: AeadInOut + KeyInit + Send + Sync> MessageDecrypter for Tls12<A> {
    fn decrypt<'a>(&mut self, mut m: InboundOpaqueMessage<'a>, seq: u64) -> Result<InboundPlainMessage<'a>, Error> {
        let len = m.payload.len().checked_sub(self.sent + TAG).ok_or(Error::DecryptError)?;
        let mut nonce = Nonce::new(&self.iv.into(), seq).0;
        nonce[12 - self.sent..].copy_from_slice(&m.payload[..self.sent]);
        let aad = cipher::make_tls12_aad(seq, m.typ, m.version, len);
        open(&self.cipher, &nonce, &aad, &mut m.payload[self.sent..]).ok_or(Error::DecryptError)?;
        m.payload.copy_within(self.sent..self.sent + len, 0);
        m.payload.truncate(len);
        Ok(m.into_plain_message())
    }
}

struct Aead<A> {
    key: usize,
    /// The fixed part of a nonce in TLS 1.2.
    fixed: usize,
    of: core::marker::PhantomData<fn() -> A>,
}

const AES128: Aead<Aes128Gcm> = Aead { key: 16, fixed: 4, of: core::marker::PhantomData };
const AES256: Aead<Aes256Gcm> = Aead { key: 32, fixed: 4, of: core::marker::PhantomData };
const CHACHA: Aead<ChaCha20Poly1305> = Aead { key: 32, fixed: 12, of: core::marker::PhantomData };

impl<A: AeadInOut + KeyInit + Send + Sync + 'static> Tls13AeadAlgorithm for Aead<A> {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        Box::new(Tls13(A::new_from_slice(key.as_ref()).ok(), iv))
    }
    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        Box::new(Tls13(A::new_from_slice(key.as_ref()).ok(), iv))
    }
    fn key_len(&self) -> usize {
        self.key
    }
    /// For handing a connection to the kernel, which we do not have.
    fn extract_keys(&self, _: AeadKey, _: Iv) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Err(UnsupportedOperationError)
    }
}

impl<A> Aead<A> {
    fn tls12(&self, key: &[u8], fixed: &[u8], explicit: &[u8]) -> Tls12<A>
    where
        A: AeadInOut + KeyInit,
    {
        let mut iv = [0; 12];
        let (a, b) = iv.split_at_mut(self.fixed);
        let fits = a.len() == fixed.len() && (explicit.is_empty() || b.len() == explicit.len());
        if fits {
            a.copy_from_slice(fixed);
            b[..explicit.len()].copy_from_slice(explicit);
        }
        Tls12 { cipher: A::new_from_slice(key).ok().filter(|_| fits), iv, sent: 12 - self.fixed }
    }
}

impl<A: AeadInOut + KeyInit + Send + Sync + 'static> Tls12AeadAlgorithm for Aead<A> {
    fn encrypter(&self, key: AeadKey, iv: &[u8], explicit: &[u8]) -> Box<dyn MessageEncrypter> {
        Box::new(self.tls12(key.as_ref(), iv, explicit))
    }
    fn decrypter(&self, key: AeadKey, iv: &[u8]) -> Box<dyn MessageDecrypter> {
        Box::new(self.tls12(key.as_ref(), iv, &[]))
    }
    fn key_block_shape(&self) -> KeyBlockShape {
        let explicit_nonce_len = if self.fixed == 12 { 0 } else { EXPLICIT };
        KeyBlockShape { enc_key_len: self.key, fixed_iv_len: self.fixed, explicit_nonce_len }
    }
    fn extract_keys(
        &self,
        _: AeadKey,
        _: &[u8],
        _: &[u8],
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Err(UnsupportedOperationError)
    }
}

macro_rules! suite13 {
    ($name:ident, $hash:ident, $aead:ident) => {
        SupportedCipherSuite::Tls13(&Tls13CipherSuite {
            common: common(CipherSuite::$name, &$hash),
            hkdf_provider: &tls13::HkdfUsingHmac(&$hash),
            aead_alg: &$aead,
            quic: None,
        })
    };
}
macro_rules! suite12 {
    ($name:ident, $sign:ident, $hash:ident, $aead:ident) => {
        SupportedCipherSuite::Tls12(&Tls12CipherSuite {
            common: common(CipherSuite::$name, &$hash),
            prf_provider: &tls12::PrfUsingHmac(&$hash),
            kx: KeyExchangeAlgorithm::ECDHE,
            sign: $sign,
            aead_alg: &$aead,
        })
    };
}

const fn common(suite: CipherSuite, hash_provider: &'static dyn hash::Hash) -> CipherSuiteCommon {
    // New keys after 2^23 records: the limit for AES-GCM in RFC 8446, 5.5.
    CipherSuiteCommon { suite, hash_provider, confidentiality_limit: 1 << 23 }
}

/// AES-128 first: the chip's cores are slow, and the shorter key is enough.
static SUITES: &[SupportedCipherSuite] = &[
    suite13!(TLS13_AES_128_GCM_SHA256, SHA256, AES128),
    suite13!(TLS13_CHACHA20_POLY1305_SHA256, SHA256, CHACHA),
    suite13!(TLS13_AES_256_GCM_SHA384, SHA384, AES256),
    suite12!(TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256, BY_ECDSA, SHA256, AES128),
    suite12!(TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256, BY_RSA, SHA256, AES128),
    suite12!(TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256, BY_ECDSA, SHA256, CHACHA),
    suite12!(TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256, BY_RSA, SHA256, CHACHA),
    suite12!(TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384, BY_ECDSA, SHA384, AES256),
    suite12!(TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384, BY_RSA, SHA384, AES256),
];

static BY_ECDSA: &[SignatureScheme] =
    &[SignatureScheme::ECDSA_NISTP256_SHA256, SignatureScheme::ECDSA_NISTP384_SHA384, SignatureScheme::ED25519];
static BY_RSA: &[SignatureScheme] = &[
    SignatureScheme::RSA_PSS_SHA256,
    SignatureScheme::RSA_PSS_SHA384,
    SignatureScheme::RSA_PSS_SHA512,
    SignatureScheme::RSA_PKCS1_SHA256,
    SignatureScheme::RSA_PKCS1_SHA384,
    SignatureScheme::RSA_PKCS1_SHA512,
];

// Signatures.

#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    P256,
    P384,
    Pkcs1,
    Pss,
    Ed25519,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sha {
    S256,
    S384,
    S512,
}

#[derive(Debug)]
struct Check(How, Sha);

/// Room for the longest hash.
#[inline(never)]
fn digest(sha: Sha, message: &[u8], out: &mut [u8; 64]) -> usize {
    let mut put = |h: &[u8]| {
        out[..h.len()].copy_from_slice(h);
        h.len()
    };
    match sha {
        Sha::S256 => put(&Sha256::digest(message)),
        Sha::S384 => put(&Sha384::digest(message)),
        Sha::S512 => put(&Sha512::digest(message)),
    }
}

impl Check {
    /// A function for each kind, not inlined: together they would need the
    /// stack for all of them at once, below which RSA needs the most.
    fn verify(&self, key: &[u8], message: &[u8], signature: &[u8]) -> Option<()> {
        if self.0 == How::Ed25519 {
            return ed25519_verify(key, message, signature);
        }
        let mut room = [0; 64];
        let n = digest(self.1, message, &mut room);
        let hash = &room[..n];
        match self.0 {
            How::P256 => p256_verify(key, hash, signature),
            How::P384 => p384_verify(key, hash, signature),
            How::Pkcs1 | How::Pss => rsa_verify(self, key, hash, signature),
            How::Ed25519 => None,
        }
    }
}

#[inline(never)]
fn ed25519_verify(key: &[u8], message: &[u8], signature: &[u8]) -> Option<()> {
    let key = ed25519_dalek::VerifyingKey::from_bytes(key.try_into().ok()?).ok()?;
    key.verify_strict(message, &ed25519_dalek::Signature::from_slice(signature).ok()?).ok()
}

#[inline(never)]
fn p256_verify(key: &[u8], hash: &[u8], signature: &[u8]) -> Option<()> {
    let key = p256::ecdsa::VerifyingKey::from_sec1_bytes(key).ok()?;
    key.verify_prehash(hash, &p256::ecdsa::Signature::from_der(signature).ok()?).ok()
}

#[inline(never)]
fn p384_verify(key: &[u8], hash: &[u8], signature: &[u8]) -> Option<()> {
    let key = p384::ecdsa::VerifyingKey::from_sec1_bytes(key).ok()?;
    key.verify_prehash(hash, &p384::ecdsa::Signature::from_der(signature).ok()?).ok()
}

#[inline(never)]
fn rsa_verify(check: &Check, key: &[u8], hash: &[u8], signature: &[u8]) -> Option<()> {
    use rsa::traits::PublicKeyParts;
    use rsa::{Pkcs1v15Sign, Pss, PublicKey, pkcs1::DecodeRsaPublicKey};
    let key = PublicKey::from_pkcs1_der(key).ok()?;
    // Shorter ones can be broken; longer ones would keep the processor busy
    // for as long as a hostile server likes.
    if !(2048..=4096).contains(&key.n().bit_width()) {
        return None;
    }
    let done = match (check.0, check.1) {
        (How::Pkcs1, Sha::S256) => key.verify(Pkcs1v15Sign::new::<Sha256>(), hash, signature),
        (How::Pkcs1, Sha::S384) => key.verify(Pkcs1v15Sign::new::<Sha384>(), hash, signature),
        (How::Pkcs1, Sha::S512) => key.verify(Pkcs1v15Sign::new::<Sha512>(), hash, signature),
        (_, Sha::S256) => key.verify(Pss::<Sha256>::new(), hash, signature),
        (_, Sha::S384) => key.verify(Pss::<Sha384>::new(), hash, signature),
        (_, Sha::S512) => key.verify(Pss::<Sha512>::new(), hash, signature),
    };
    done.ok()
}

impl SignatureVerificationAlgorithm for Check {
    fn verify_signature(&self, key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), InvalidSignature> {
        self.verify(key, message, signature).ok_or(InvalidSignature)
    }

    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        match self.0 {
            How::P256 => alg_id::ECDSA_P256,
            How::P384 => alg_id::ECDSA_P384,
            How::Pkcs1 | How::Pss => alg_id::RSA_ENCRYPTION,
            How::Ed25519 => alg_id::ED25519,
        }
    }

    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        match (self.0, self.1) {
            (How::P256 | How::P384, Sha::S256) => alg_id::ECDSA_SHA256,
            (How::P256 | How::P384, Sha::S384) => alg_id::ECDSA_SHA384,
            (How::P256 | How::P384, Sha::S512) => alg_id::ECDSA_SHA512,
            (How::Pkcs1, Sha::S256) => alg_id::RSA_PKCS1_SHA256,
            (How::Pkcs1, Sha::S384) => alg_id::RSA_PKCS1_SHA384,
            (How::Pkcs1, Sha::S512) => alg_id::RSA_PKCS1_SHA512,
            (How::Pss, Sha::S256) => alg_id::RSA_PSS_SHA256,
            (How::Pss, Sha::S384) => alg_id::RSA_PSS_SHA384,
            (How::Pss, Sha::S512) => alg_id::RSA_PSS_SHA512,
            (How::Ed25519, _) => alg_id::ED25519,
        }
    }
}

const P256_256: &dyn SignatureVerificationAlgorithm = &Check(How::P256, Sha::S256);
const P256_384: &dyn SignatureVerificationAlgorithm = &Check(How::P256, Sha::S384);
const P384_256: &dyn SignatureVerificationAlgorithm = &Check(How::P384, Sha::S256);
const P384_384: &dyn SignatureVerificationAlgorithm = &Check(How::P384, Sha::S384);
const PKCS1_256: &dyn SignatureVerificationAlgorithm = &Check(How::Pkcs1, Sha::S256);
const PKCS1_384: &dyn SignatureVerificationAlgorithm = &Check(How::Pkcs1, Sha::S384);
const PKCS1_512: &dyn SignatureVerificationAlgorithm = &Check(How::Pkcs1, Sha::S512);
const PSS_256: &dyn SignatureVerificationAlgorithm = &Check(How::Pss, Sha::S256);
const PSS_384: &dyn SignatureVerificationAlgorithm = &Check(How::Pss, Sha::S384);
const PSS_512: &dyn SignatureVerificationAlgorithm = &Check(How::Pss, Sha::S512);
const ED: &dyn SignatureVerificationAlgorithm = &Check(How::Ed25519, Sha::S512);

static SIGNATURES: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[P256_256, P256_384, P384_256, P384_384, PKCS1_256, PKCS1_384, PKCS1_512, PSS_256, PSS_384, PSS_512, ED],
    mapping: &[
        // In TLS 1.2 a hash is not tied to a curve; the first one counts in 1.3.
        (SignatureScheme::ECDSA_NISTP256_SHA256, &[P256_256, P384_256]),
        (SignatureScheme::ECDSA_NISTP384_SHA384, &[P384_384, P256_384]),
        (SignatureScheme::ED25519, &[ED]),
        (SignatureScheme::RSA_PSS_SHA256, &[PSS_256]),
        (SignatureScheme::RSA_PSS_SHA384, &[PSS_384]),
        (SignatureScheme::RSA_PSS_SHA512, &[PSS_512]),
        (SignatureScheme::RSA_PKCS1_SHA256, &[PKCS1_256]),
        (SignatureScheme::RSA_PKCS1_SHA384, &[PKCS1_384]),
        (SignatureScheme::RSA_PKCS1_SHA512, &[PKCS1_512]),
    ],
};
