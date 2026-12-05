use roaring::RoaringBitmap;
use rustc_hash::FxHashMap;

pub struct TrigramIndex {
    /// Trigram `b0 | b1<<8 | b2<<16` → entry IDs.
    map: FxHashMap<u32, RoaringBitmap>,
    /// Kaç dosya indekste (fallback eşiği için).
    total: u32,
}

impl TrigramIndex {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Bir ad/yol için ASCII-küçük harfli trigramlar.
    #[inline]
    pub fn trigrams(s: &str) -> impl Iterator<Item = u32> + '_ {
        s.as_bytes().windows(3).map(|w| {
            (w[0].to_ascii_lowercase() as u32)
                | ((w[1].to_ascii_lowercase() as u32) << 8)
                | ((w[2].to_ascii_lowercase() as u32) << 16)
        })
    }

    pub fn build<I: IntoIterator<Item = String>>(paths: I) -> Self {
        let mut pairs: Vec<u64> = Vec::with_capacity(1 << 20);
        let mut n: u32 = 0;
        for (id, p) in paths.into_iter().enumerate() {
            let id = id as u32;
            n = n.max(id + 1);
            let mut tris: Vec<u32> = Self::trigrams(&p).collect();
            tris.sort_unstable();
            tris.dedup();
            for tri in tris {
                pairs.push(((tri as u64) << 32) | id as u64);
            }
        }
        use rayon::prelude::*;
        pairs.par_sort_unstable();
        let mut map: FxHashMap<u32, RoaringBitmap> = FxHashMap::default();
        let mut i = 0;
        while i < pairs.len() {
            let tri = (pairs[i] >> 32) as u32;
            let mut bm = RoaringBitmap::new();
            while i < pairs.len() && (pairs[i] >> 32) as u32 == tri {
                bm.insert((pairs[i] & 0xFFFF_FFFF) as u32);
                i += 1;
            }
            map.insert(tri, bm);
        }
        Self { map, total: n }
    }

    /// `needle`'ların hepsini içeren dosya ID'leri.
    /// - İndeks boşsa `None` (lineer tarama)
    /// - Herhangi bir `needle` 3 bayttan kısaysa `None`
    /// - Aday kümesi dosyaların %30'undan fazlaysa `None`
    pub fn lookup(&self, needles: &[&str]) -> Option<RoaringBitmap> {
        if self.map.is_empty() {
            return None;
        }
        let mut result: Option<RoaringBitmap> = None;
        for needle in needles {
            if needle.len() < 3 {
                return None;
            }
            let mut set: Option<RoaringBitmap> = None;
            let mut prev: Option<u32> = None;
            for tri in Self::trigrams(needle) {
                if Some(tri) == prev {
                    continue;
                }
                prev = Some(tri);
                let Some(bm) = self.map.get(&tri) else {
                    return Some(RoaringBitmap::new());
                };
                set = Some(match set {
                    None => bm.clone(),
                    Some(acc) => &acc & bm,
                });
            }
            let s = set.unwrap_or_default();
            result = Some(match result {
                None => s,
                Some(r) => &r & &s,
            });
        }
        let result = result?;
        if self.total > 0 && result.len() * 10 > self.total as u64 * 3 {
            return None;
        }
        Some(result)
    }
}