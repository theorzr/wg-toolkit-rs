use std::io::{self, Read, Seek};

use glam::{Affine3A, Mat4};

use crate::util::io::WgReadExt;

use super::SpaceSection;


/// The bit of an instance index that makes it a placed prefab's, in `Gobj`.
pub const PREFAB_INSTANCE: u32 = 1 << 30;


/// `Gobj`: the CGF prefabs placed in the space whole, a map's scenario say, the
/// bridge of Mountain Pass and its destruction. Only its first vector is known.
#[derive(Debug)]
pub struct Gobj {
    pub prefabs: Vec<PrefabInstance>,
}

/// A CGF prefab placed in the space.
#[derive(Debug, Clone, Copy)]
pub struct PrefabInstance {
    /// From the prefab's frame to the space's.
    pub transform: Affine3A,
    /// Its game object's id.
    pub uuid: [u8; 16],
    /// In which game modes it is, as [`super::StaticModelInstance::visibility_mask`].
    pub visibility_mask: u32,
    /// Its `.prefab` resource.
    pub prefab_fnv: u32,
}

impl PrefabInstance {

    /// The instance its triangles are of, see [`PREFAB_INSTANCE`], from its index in
    /// [`Gobj`].
    pub fn instance(index: usize) -> u32 {
        PREFAB_INSTANCE | index as u32
    }

}

impl SpaceSection for Gobj {

    const ID: [u8; 4] = *b"GOBJ";

    fn decode<R: Read + Seek>(read: &mut R) -> io::Result<Self> {

        // Each transform a row-major matrix of its scaled axes then its translation,
        // as glam reads columns, as in `Bsmi`.
        let prefabs = read.read_vector(|buf| {

            let mut values = [0.0; 16];
            for value in &mut values {
                *value = buf.read_f32()?;
            }

            let mut uuid = [0; 16];
            buf.read_exact(&mut uuid)?;

            Ok(PrefabInstance {
                transform: Affine3A::from_mat4(Mat4::from_cols_array(&values)),
                uuid,
                visibility_mask: buf.read_u32()?,
                prefab_fnv: buf.read_u32()?,
            })

        })?;

        Ok(Self { prefabs })

    }

}
