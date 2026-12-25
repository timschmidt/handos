//! Where every node of an extract is, in 5 to 7 bytes each.
use hand_map::format::LatLon;

/// Nodes per block: a search ends in a walk through one block.
const BLOCK: usize = 32;

/// Nodes in ascending order of their numbers, as differences.
#[derive(Default)]
pub struct Nodes {
    /// First number and offset of each block.
    index: Vec<(i64, u64)>,
    data: Vec<u8>,
    last: i64,
}

fn put(out: &mut Vec<u8>, mut v: u64) {
    while v > 0x7f {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get(data: &[u8], at: &mut usize) -> u64 {
    let (mut v, mut shift) = (0, 0);
    loop {
        let b = data[*at];
        *at += 1;
        v |= u64::from(b & 0x7f) << shift;
        shift += 7;
        if b < 0x80 {
            return v;
        }
    }
}

fn fold(v: i32) -> u64 {
    u64::from((v << 1 ^ v >> 31) as u32)
}

fn unfold(v: u64) -> i32 {
    (v as u32 >> 1) as i32 ^ -((v & 1) as i32)
}

impl Nodes {
    /// Pack one block of the file. `None` if its numbers do not ascend.
    pub fn pack(nodes: &[(i64, LatLon)]) -> Option<Self> {
        let mut out = Self { last: nodes.last()?.0, ..Self::default() };
        for chunk in nodes.chunks(BLOCK) {
            out.index.push((chunk[0].0, out.data.len() as u64));
            let mut last = (chunk[0].0, LatLon::default());
            for &(id, at) in chunk {
                put(&mut out.data, u64::try_from(id.checked_sub(last.0)?).ok()?);
                put(&mut out.data, fold(at.lat.wrapping_sub(last.1.lat)));
                put(&mut out.data, fold(at.lon.wrapping_sub(last.1.lon)));
                last = (id, at);
            }
        }
        out.index.is_sorted().then_some(out)
    }

    /// Append a pack; false if it does not follow the last one.
    pub fn append(&mut self, other: Self) -> bool {
        if other.index.first().is_none_or(|f| !self.index.is_empty() && f.0 <= self.last) {
            return other.index.is_empty();
        }
        let base = self.data.len() as u64;
        self.index.extend(other.index.iter().map(|&(id, at)| (id, at + base)));
        self.data.extend(other.data);
        self.last = other.last;
        true
    }

    pub fn find(&self, id: i64) -> Option<LatLon> {
        let block = self.index.partition_point(|b| b.0 <= id).checked_sub(1)?;
        let mut at = self.index[block].1 as usize;
        let end = self.index.get(block + 1).map_or(self.data.len(), |b| b.1 as usize);
        let (mut n, mut p) = (self.index[block].0, LatLon::default());
        while at < end {
            n += get(&self.data, &mut at) as i64;
            p.lat = p.lat.wrapping_add(unfold(get(&self.data, &mut at)));
            p.lon = p.lon.wrapping_add(unfold(get(&self.data, &mut at)));
            if n >= id {
                return (n == id).then_some(p);
            }
        }
        None
    }

    pub fn bytes(&self) -> usize {
        self.data.len() + self.index.len() * size_of::<(i64, u64)>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_was_put_in_and_nothing_else() {
        let mut s = 3u32;
        let mut next = || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            s >> 4
        };
        let mut id = 0i64;
        let all: Vec<(i64, LatLon)> = (0..5000)
            .map(|i| {
                id += 1 + i64::from(next() % if i % 100 == 0 { 1 << 27 } else { 5 });
                (id, LatLon { lat: next() as i32 - (1 << 27), lon: (next() << 4) as i32 })
            })
            .collect();
        let mut n = Nodes::default();
        for c in all.chunks(777) {
            assert!(n.append(Nodes::pack(c).unwrap()));
        }
        let map: std::collections::HashMap<_, _> = all.iter().copied().collect();
        for &(id, at) in &all {
            assert_eq!(n.find(id), Some(at));
            assert_eq!(n.find(id + 1), map.get(&(id + 1)).copied());
        }
        assert_eq!((n.find(0), n.find(i64::MAX), Nodes::default().find(5)), (None, None, None));
        assert!(!n.append(Nodes::pack(&all[..3]).unwrap()));
        assert!(Nodes::pack(&[all[1], all[0]]).is_none());
    }
}
