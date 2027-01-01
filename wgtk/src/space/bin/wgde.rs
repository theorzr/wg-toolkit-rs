use std::io::{self, Read, Seek};

use crate::util::io::WgReadExt;

use super::{invalid, SpaceSection, SpeedTreeId};


/// The bit of an instance index that makes it a speed tree's, in `Sptr`.
pub const TREE_INSTANCE: u32 = 1 << 31;


/// `Wgde`: the space's destructibles as the client numbers them, by the 100 m chunk
/// they are in then their index in it: what the server's `AreaDestructibles` entity of a
/// chunk lists as destroyed, see the client's `AreaDestructibles.pyc`. Each is placed
/// static models of [`super::Bsmi`], a speed tree of [`super::Sptr`], or nothing.
///
/// Its first vector holds each chunk's id, `(x + 127) << 8 | (z + 127)` of its grid
/// indexes, then the first of its destructibles in the second vector and how many it
/// has; the second each destructible's first and last instance in the third, inclusive,
/// none when the last comes before the first; the third the instances' indexes in
/// `Bsmi`, or with their top bit set, in `Sptr`: a tree, alone in its destructible. On
/// Malinovka, 4739 of its 6140 speed trees are numbered so, each in the chunk it
/// stands in but 5 at their edge.
///
/// ```text
///   chunks                    ranges                   instances
///   (chunk id, first, count)  (first, last) into       BSMI index, or
///                             instances, inclusive     2^31 + SPTR index
///   ┌──────────────┐          ┌──────────┐ index 0     ┌───────────┐
///   │ 0x8083, 0, 3 │ ───────▶ │ 0, 1     │ ──────────▶ │ 5390      │  one destructible,
///   │ 0x8084, 3, 1 │ ──┐      │ 2, 2     │ index 1     │ 5391      │  two placed models
///   └──────────────┘   │      │ 3, 3     │ index 2     │ 5387      │
///                      │      ├──────────┤             │ 2^31 + 12 │  a tree, SPTR's 13th
///                      └────▶ │ 4, 3     │ nothing     └───────────┘
///                             └──────────┘
/// ```
///
/// A destructible's index within its chunk is its rank in the chunk's run of ranges:
/// it's the `index` the client's `AreaDestructibles` lists use. The ids and indexes
/// above are an example, not a real map's. The numbering was checked on the Graf
/// Zeppelin capture: the six things the real server said a driving Pershing broke all
/// matched.
#[derive(Debug)]
pub struct Wgde {
    pub destructibles: Vec<WgdeDestructible>,
}

/// A destructible of the space, see [`Wgde`].
#[derive(Debug, Clone)]
pub struct WgdeDestructible {
    /// The id of the chunk it is in.
    pub chunk_id: u16,
    /// Its index in its chunk.
    pub index: u16,
    /// Its static model instances, their indexes in `Bsmi`.
    pub instances: Vec<u32>,
    /// Its speed trees: one at most, and no instance then.
    pub trees: Vec<SpeedTreeId>,
}

impl SpaceSection for Wgde {

    const ID: [u8; 4] = *b"WGDE";

    fn decode<R: Read + Seek>(read: &mut R) -> io::Result<Self> {

        let chunks = read.read_vector(|buf| Ok((buf.read_u32()?, buf.read_u32()?, buf.read_u32()?)))?;
        let ranges = read.read_vector(|buf| Ok((buf.read_u32()?, buf.read_u32()?)))?;
        let instances = read.read_vector(|buf| buf.read_u32())?;

        let mut destructibles = Vec::with_capacity(ranges.len());
        for (chunk_id, first, count) in chunks {
            let chunk_id = u16::try_from(chunk_id).map_err(|_| invalid("destructible chunk id out of range"))?;
            for index in 0..count {
                let Some(&(first_instance, last_instance)) = ranges.get((first + index) as usize) else {
                    return Err(invalid("destructible out of its chunk's range"));
                };
                let mut own = Vec::new();
                let mut trees = Vec::new();
                if last_instance != u32::MAX {
                    for instance in first_instance..=last_instance {
                        let Some(&instance) = instances.get(instance as usize) else {
                            return Err(invalid("destructible instance out of range"));
                        };
                        if instance & TREE_INSTANCE != 0 {
                            trees.push(SpeedTreeId(instance & !TREE_INSTANCE));
                        } else {
                            own.push(instance);
                        }
                    }
                }
                destructibles.push(WgdeDestructible {
                    chunk_id,
                    index: index as u16,
                    instances: own,
                    trees,
                });
            }
        }

        Ok(Self { destructibles })

    }

}
