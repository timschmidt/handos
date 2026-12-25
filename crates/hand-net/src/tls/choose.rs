// The choice of roots, shared by `examples/roots.rs` and the test.

use rustls::pki_types::{CertificateDer, TrustAnchor};

/// Common name, and unit if the name is not enough.
const OURS: &[(&str, &str)] = &[
    ("ISRG Root X1", ""),
    ("ISRG Root X2", ""),
    ("GTS Root R1", ""),
    ("GTS Root R3", ""),
    ("GTS Root R4", ""),
    ("GlobalSign", "GlobalSign ECC Root CA - R4"),
    ("GlobalSign", "GlobalSign ECC Root CA - R5"),
    ("GlobalSign", "GlobalSign Root CA - R3"),
    ("GlobalSign", "GlobalSign Root CA - R6"),
    ("GlobalSign Root E46", ""),
    ("GlobalSign Root R46", ""),
    ("DigiCert Global Root G2", ""),
    ("DigiCert Global Root G3", ""),
    ("DigiCert TLS ECC P384 Root G5", ""),
    ("DigiCert TLS RSA4096 Root G5", ""),
    ("Amazon Root CA 1", ""),
    ("Amazon Root CA 2", ""),
    ("Amazon Root CA 3", ""),
    ("Amazon Root CA 4", ""),
    ("Starfield Services Root Certificate Authority - G2", ""),
    ("Microsoft ECC Root Certificate Authority 2017", ""),
    ("Microsoft RSA Root Certificate Authority 2017", ""),
    ("USERTrust ECC Certification Authority", ""),
    ("USERTrust RSA Certification Authority", ""),
    ("COMODO ECC Certification Authority", ""),
    ("COMODO RSA Certification Authority", ""),
    ("Sectigo Public Server Authentication Root E46", ""),
    ("Sectigo Public Server Authentication Root R46", ""),
    ("SSL.com Root Certification Authority ECC", ""),
    ("SSL.com Root Certification Authority RSA", ""),
    ("SSL.com TLS ECC Root CA 2022", ""),
    ("SSL.com TLS RSA Root CA 2022", ""),
    ("Go Daddy Root Certificate Authority - G2", ""),
    ("IdenTrust Commercial Root CA 1", ""),
    ("HARICA TLS ECC Root CA 2021", ""),
    ("HARICA TLS RSA Root CA 2021", ""),
];

/// The texts of a kind (last byte of the object identifier 2.5.4.x) in a name.
fn texts(name: &[u8], kind: u8) -> Vec<String> {
    let mark = [6, 3, 0x55, 4, kind];
    let at = name.windows(5).enumerate().filter(|(_, w)| *w == mark).map(|(i, _)| i + 5);
    at.map(|i| String::from_utf8_lossy(&name[i + 2..][..usize::from(name[i + 1])]).into_owned()).collect()
}

fn anchor(cert: &CertificateDer<'_>) -> TrustAnchor<'static> {
    let mut store = rustls::RootCertStore::empty();
    store.add(cert.clone()).expect("a root that rustls can read");
    store.roots.remove(0)
}

/// The part of `roots.rs` below the date.
fn list() -> String {
    let all: Vec<_> = webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().map(anchor).collect();
    let bytes = |b: &[u8]| {
        let text: String = b.iter().flat_map(|b| std::ascii::escape_default(*b)).map(char::from).collect();
        format!("Der::from_slice(b\"{text}\")")
    };
    let mut out = String::from("#[rustfmt::skip]\npub static ROOTS: &[TrustAnchor<'static>] = &[\n");
    for (name, unit) in OURS {
        let fits = |a: &&TrustAnchor<'_>| {
            texts(&a.subject, 3) == [*name] && (unit.is_empty() || texts(&a.subject, 11) == [*unit])
        };
        let found: Vec<_> = all.iter().filter(fits).collect();
        let [a] = found[..] else { panic!("{} roots with the name {name} {unit} in Mozilla's list", found.len()) };
        let limits = a.name_constraints.as_ref().map_or("None".into(), |n| format!("Some({})", bytes(n)));
        out += &format!(
            "    // {name}{}{unit}\n    TrustAnchor {{\n        subject: {},\n        subject_public_key_info: {},\n        name_constraints: {limits},\n    }},\n",
            if unit.is_empty() { "" } else { ", " },
            bytes(&a.subject),
            bytes(&a.subject_public_key_info),
        );
    }
    out + "];\n"
}
