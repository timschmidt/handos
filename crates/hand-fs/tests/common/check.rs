//! An independent reader of FAT12/16/32 and exFAT images: from the
//! specifications, sharing no code with the crate it checks. It lists every
//! file with the clusters its chain holds and says what is wrong with them.

use std::collections::{BTreeMap, HashMap};

pub type Read<'a> = &'a dyn Fn(u32) -> [u8; 512];

/// A file or folder of the image.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    pub dir: bool,
    pub data: Vec<u8>,
}

/// What the image holds.
#[derive(Default)]
pub struct Found {
    /// By path; a FAT file whose long name is broken has its short one.
    pub nodes: BTreeMap<String, Node>,
    /// A cluster that is free and in a chain, or in two; a link that leads
    /// nowhere; a chain shorter than its file; two entries of one name;
    /// entries behind a folder's end.
    pub problems: Vec<String>,
    /// Clusters marked used that no entry leads to.
    pub lost: u32,
}

fn w16(b: &[u8], o: usize) -> u32 {
    u32::from(b[o]) | u32::from(b[o + 1]) << 8
}
fn w32(b: &[u8], o: usize) -> u32 {
    w16(b, o) | w16(b, o + 2) << 16
}
fn w64(b: &[u8], o: usize) -> u64 {
    u64::from(w32(b, o)) | u64::from(w32(b, o + 4)) << 32
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    F12,
    F16,
    F32,
    Ex,
}

struct Img<'a> {
    rd: Read<'a>,
    kind: Kind,
    fat: u32,
    heap: u32,
    spc: u32,
    count: u32,
    root: u32,
    root_lba: u32,
    root_sectors: u32,
    bitmap: Vec<u8>,
    /// Each cluster in a chain and whose it is.
    owner: HashMap<u32, String>,
    /// No operation is under way.
    done: bool,
    out: Found,
}

impl Img<'_> {
    fn valid(&self, c: u32) -> bool {
        c >= 2 && c < self.count + 2
    }
    fn fat_byte(&self, o: u32) -> u32 {
        u32::from((self.rd)(self.fat + o / 512)[(o % 512) as usize])
    }
    /// The FAT entry, end marks as `u32::MAX`.
    fn link(&self, c: u32) -> u32 {
        let (v, end) = match self.kind {
            Kind::F12 => {
                let o = c * 3 / 2;
                let v = self.fat_byte(o) | self.fat_byte(o + 1) << 8;
                (if c % 2 == 1 { v >> 4 } else { v & 0xFFF }, 0xFF8)
            }
            Kind::F16 => (w16(&(self.rd)(self.fat + c / 256), (c % 256) as usize * 2), 0xFFF8),
            Kind::F32 => (w32(&(self.rd)(self.fat + c / 128), (c % 128) as usize * 4) & 0x0FFF_FFFF, 0x0FFF_FFF8),
            Kind::Ex => (w32(&(self.rd)(self.fat + c / 128), (c % 128) as usize * 4), 0xFFFF_FFFF),
        };
        if v >= end { u32::MAX } else { v }
    }
    fn used(&self, c: u32) -> bool {
        if self.kind == Kind::Ex {
            self.bitmap[(c - 2) as usize / 8] >> ((c - 2) % 8) & 1 == 1
        } else {
            self.link(c) != 0
        }
    }
    /// Every cluster of a chain (to its end mark, not to the file's size),
    /// each claimed for `who`.
    fn chain(&mut self, who: &str, first: u32, contig: Option<u32>) -> Vec<u32> {
        let mut v = Vec::new();
        let mut c = first;
        loop {
            if !self.valid(c) {
                self.out.problems.push(format!("{who}: cluster {c:#x} after {} of them", v.len()));
                break;
            }
            if let Some(o) = self.owner.insert(c, who.to_string()) {
                self.out.problems.push(format!("cluster {c} is in {o} and in {who} (its number {})", v.len()));
                break;
            }
            if !self.used(c) {
                self.out.problems.push(format!("cluster {c} is free and number {} of {who}", v.len()));
            }
            v.push(c);
            c = match contig {
                Some(n) if v.len() as u32 >= n => break,
                Some(_) => c + 1,
                None => self.link(c),
            };
            if c == u32::MAX {
                break;
            }
        }
        v
    }
    fn bytes(&self, chain: &[u32]) -> Vec<u8> {
        let mut v = Vec::with_capacity(chain.len() * self.spc as usize * 512);
        for &c in chain {
            for k in 0..self.spc {
                v.extend_from_slice(&(self.rd)(self.heap + (c - 2) * self.spc + k));
            }
        }
        v
    }
    fn file(&mut self, who: &str, first: u32, size: u64, valid: u64, contig: bool) -> Vec<u8> {
        let cb = u64::from(self.spc) * 512;
        if size.div_ceil(cb) > u64::from(self.count) {
            self.out.problems.push(format!("{who}: {size} bytes"));
            return Vec::new();
        }
        let need = size.div_ceil(cb) as u32;
        if first == 0 {
            if size != 0 {
                self.out.problems.push(format!("{who}: {size} bytes and no cluster"));
            }
            return Vec::new();
        }
        let ch = self.chain(who, first, contig.then_some(need));
        if (ch.len() as u32) < need {
            self.out.problems.push(format!("{who}: {} clusters for {size} bytes", ch.len()));
            return Vec::new();
        }
        let mut d = self.bytes(&ch[..need as usize]);
        d.truncate(size as usize);
        d[valid.min(size) as usize..].fill(0);
        d
    }
    fn add(&mut self, path: String, n: Node) {
        if self.out.nodes.insert(path.clone(), n).is_some() {
            self.out.problems.push(format!("two entries named {path}"));
        }
    }

    /// Nothing may stand behind a folder's end mark: it comes to light when
    /// the next file is written over the mark.
    fn behind_the_end(&mut self, path: &str, raw: &[u8]) {
        let end = raw.chunks(32).position(|e| e[0] == 0);
        if let Some(n) = end
            && raw[n * 32..].chunks(32).any(|e| e[0] != 0)
        {
            self.out.problems.push(format!("{path}/: entries behind the end, slot {n}"));
        }
    }

    /// `me`: the folder's first cluster, 0 for the root.
    fn fat_dir(&mut self, path: &str, raw: &[u8], depth: u32, me: u32) {
        self.behind_the_end(path, raw);
        let mut long: Vec<(u8, u8, Vec<u16>)> = Vec::new();
        for e in raw.chunks(32) {
            if e[0] == 0 {
                break;
            }
            if e[0] == 0xE5 {
                long.clear();
                continue;
            }
            if e[11] & 0x3F == 0x0F {
                let u: Vec<u16> = (1..11).chain(14..26).chain(28..32).step_by(2).map(|o| w16(e, o) as u16).collect();
                if e[0] & 0x40 != 0 {
                    long.clear();
                }
                if e[0] & 0x40 != 0 || !long.is_empty() {
                    long.push((e[0] & 0x3F, e[13], u));
                }
                continue;
            }
            if e[11] & 8 != 0 || e[0] == b'.' {
                long.clear();
                continue;
            }
            let sum = e[..11].iter().fold(0u8, |s, &b| s.rotate_right(1).wrapping_add(b));
            let whole = !long.is_empty()
                && long.iter().enumerate().all(|(i, l)| usize::from(l.0) == long.len() - i && l.1 == sum);
            let name = if whole {
                let u: Vec<u16> = long.iter().rev().flat_map(|l| l.2.clone()).take_while(|&u| u != 0).collect();
                String::from_utf16_lossy(&u)
            } else {
                let part = |b: &[u8], low: bool| {
                    let s = String::from_utf8_lossy(b).trim_end().to_string();
                    if low { s.to_lowercase() } else { s }
                };
                let (a, b) = (part(&e[..8], e[12] & 8 != 0), part(&e[8..11], e[12] & 16 != 0));
                if b.is_empty() { a } else { format!("{a}.{b}") }
            };
            long.clear();
            let p = format!("{path}/{name}");
            let first = w16(e, 26) | if self.kind == Kind::F32 { w16(e, 20) << 16 } else { 0 };
            if e[11] & 16 != 0 {
                let ch = self.chain(&p, first, None);
                let raw = self.bytes(&ch);
                self.add(p.clone(), Node { dir: true, data: vec![] });
                if raw.len() < 64 || &raw[..2] != b". " || &raw[32..34] != b".." {
                    self.out.problems.push(format!("{p}: a folder without . and .."));
                } else if depth < 8 {
                    let up = w16(&raw, 58) | if self.kind == Kind::F32 { w16(&raw, 52) << 16 } else { 0 };
                    // (A cut may leave it at the old place of a folder that moved.)
                    if self.done && up != me {
                        self.out.problems.push(format!("{p}: .. is cluster {up}, not {me}"));
                    }
                    self.fat_dir(&p, &raw, depth + 1, first);
                }
            } else {
                let size = u64::from(w32(e, 28));
                let data = self.file(&p, first, size, size, false);
                self.add(p, Node { dir: false, data });
            }
        }
    }

    fn ex_dir(&mut self, path: &str, raw: &[u8], depth: u32) {
        self.behind_the_end(path, raw);
        let es: Vec<&[u8]> = raw.chunks(32).collect();
        let mut i = 0;
        while i < es.len() && es[i][0] != 0 {
            let e = es[i];
            let n = usize::from(e[1]);
            i += 1;
            if e[0] != 0x85 || i + n > es.len() || n < 2 {
                continue;
            }
            let set = &es[i - 1..i + n];
            let mut sum = 0u16;
            for (k, e) in set.iter().enumerate() {
                for (o, &b) in e.iter().enumerate() {
                    if k > 0 || (o != 2 && o != 3) {
                        sum = sum.rotate_right(1).wrapping_add(u16::from(b));
                    }
                }
            }
            if u32::from(sum) != w16(e, 2) || set[1][0] != 0xC0 || set[2..].iter().any(|e| e[0] != 0xC1) {
                continue;
            }
            i += n;
            let s = set[1];
            let u: Vec<u16> = set[2..]
                .iter()
                .flat_map(|e| (2..32).step_by(2).map(|o| w16(e, o) as u16))
                .take(usize::from(s[3]))
                .collect();
            let p = format!("{path}/{}", String::from_utf16_lossy(&u));
            let (first, size, valid) = (w32(s, 20), w64(s, 24), w64(s, 8));
            let data = self.file(&p, first, size, valid, s[1] & 2 != 0);
            if e[4] & 16 != 0 {
                self.add(p.clone(), Node { dir: true, data: vec![] });
                if depth < 8 {
                    self.ex_dir(&p, &data, depth + 1);
                }
            } else {
                self.add(p, Node { dir: false, data });
            }
        }
    }
}

/// Read the whole image; `lost`: between two operations, so look at every cluster for the lost ones.
pub fn check(rd: Read<'_>, lost: bool) -> Found {
    let b = rd(0);
    let mut im = Img {
        rd,
        kind: Kind::Ex,
        fat: 0,
        heap: 0,
        spc: 0,
        count: 0,
        root: 0,
        root_lba: 0,
        root_sectors: 0,
        bitmap: vec![],
        owner: HashMap::new(),
        done: lost,
        out: Found::default(),
    };
    if &b[3..11] == b"EXFAT   " {
        im.fat = w32(&b, 80);
        im.heap = w32(&b, 88);
        im.count = w32(&b, 92);
        im.root = w32(&b, 96);
        im.spc = 1 << b[109];
        // The root folder without its owner first: it says where the bitmap is.
        let mut c = im.root;
        let mut raw = Vec::new();
        while c != u32::MAX && im.valid(c) && raw.len() < 1 << 22 {
            raw.extend(im.bytes(&[c]));
            c = im.link(c);
        }
        let head = |t: u8| raw.chunks(32).take_while(|e| e[0] != 0).find(|e| e[0] == t);
        {
            if let Some(e) = head(0x81) {
                let (first, len) = (w32(e, 20), im.count.div_ceil(8) as usize);
                let n = len.div_ceil(im.spc as usize * 512) as u32;
                im.bitmap = im.bytes(&(first..first + n).collect::<Vec<_>>());
                im.chain("the bitmap", first, Some(n));
            }
        }
        {
            if let Some(e) = head(0x82) {
                let n = w64(e, 24).div_ceil(u64::from(im.spc) * 512) as u32;
                im.chain("the up-case table", w32(e, 20), Some(n));
            }
        }
        im.chain("the root folder", im.root, None);
        im.ex_dir("", &raw, 0);
    } else {
        im.spc = u32::from(b[13]);
        let (rsvd, fats, roots) = (w16(&b, 14), u32::from(b[16]), w16(&b, 17));
        let total = if w16(&b, 19) != 0 { w16(&b, 19) } else { w32(&b, 32) };
        let len = if w16(&b, 22) != 0 { w16(&b, 22) } else { w32(&b, 36) };
        im.fat = rsvd;
        im.root_lba = rsvd + fats * len;
        im.root_sectors = (roots * 32).div_ceil(512);
        im.heap = im.root_lba + im.root_sectors;
        im.count = (total - im.heap) / im.spc;
        im.kind = match im.count {
            0..4085 => Kind::F12,
            4085..65525 => Kind::F16,
            _ => Kind::F32,
        };
        let raw = if im.kind == Kind::F32 {
            let ch = im.chain("the root folder", w32(&b, 44), None);
            im.bytes(&ch)
        } else {
            (0..im.root_sectors).flat_map(|k| rd(im.root_lba + k)).collect()
        };
        im.fat_dir("", &raw, 0, 0);
    }
    if lost {
        im.out.lost = (2..im.count + 2).filter(|c| im.used(*c) && !im.owner.contains_key(c)).count() as u32;
    }
    im.out
}
