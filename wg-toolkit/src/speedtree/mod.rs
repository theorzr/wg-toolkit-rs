//! A SpeedTree 6 model, a `.srt` file, as far as the server needs it: its bounds, the
//! hull of its foliage, its trunk and the triangles it draws, see [`SpeedTree`].
//!
//! The file is the SpeedTree runtime's image of the model, little-endian, its parts one
//! after the other, each aligned to 4 bytes:
//!
//! ```text
//!   version        16 bytes, "SRT 06.0.0"
//!   platform       4 bytes, the first 0 for little-endian
//!   bounds         6 floats, minimum then maximum, Y up
//!   LOD            a u32 and 4 distances
//!   wind           1308 bytes, then 31
//!   strings        16 bytes, a u32 count, two u32s for each, the second its length,
//!                  then each string, zero-padded to it
//!   collision      a u32 count of 36-byte objects
//!   billboards     3 floats, a u32 count, 16 bytes then 1 for each; the cutout's u32
//!                  vertex and index counts, if both 8 bytes per vertex and 2 per index;
//!                  84 bytes, the horizontal billboard's
//!   custom data    20 bytes
//!   render states  a u32 count, two u32s, 1 for a second and a third set of them, and
//!                  a mode; 680 bytes each, each set, then one more per set
//!   geometry       a u32 count of LODs, 24 bytes each, its draw calls' count the first
//!                  u32 and its bones' the fourth; then each LOD's draw calls, 40 bytes
//!                  each, and 48 bytes per bone
//!   vertices       each draw call's, in order: its vertices, its render state's stride
//!                  each, then its indices, u16 or u32
//! ```
//!
//! A draw call's 40 bytes give, as u32s, its render state's index third, its vertex
//! count fourth, its index count seventh, and whether its indices are u32s in the low
//! byte of the eighth. A render state's 680 bytes give its vertices' declaration, a
//! 13-byte descriptor for each property from byte 429, the position's the first: its
//! format first, 0 for floats, 1 for half floats, and its 3 components' offsets in the
//! vertex at bytes 9 to 11. Its vertices' stride is byte 663, and the index of its user
//! string, a u32, at byte 672.
//!
//! The trees' authors tag geometry that isn't drawn by its render state's user string:
//! `COLLISION` for the hull of the foliage, a closed mesh of a few dozen triangles
//! around the crown (a few spelt `COLLISIO`, some with a trailing space), `SOLID` for
//! the trunk, tetrahedra stacked up its curve to the crown, each a triangle at its foot
//! and a point at its top, and `NOCOLLIDE` for the bark. A dead tree or ivy has no
//! hull, most bushes only a box, and most bushes and young trees no trunk.

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use byteorder::{ReadBytesExt, LE};
use glam::Vec3;

use crate::res::fs::ResFilesystem;


/// How a SpeedTree 6 file starts, see the module's documentation.
const SRT_MAGIC: &[u8] = b"SRT 06.";
/// The bytes of the LOD distances, see the module's documentation.
const LOD_DISTANCES_SIZE: u64 = 20;
/// The bytes of the wind, see the module's documentation.
const WIND_SIZE: u64 = 1308 + 31;
/// The bytes before the strings' count, see the module's documentation.
const STRINGS_PREAMBLE_SIZE: u64 = 16;
/// The bytes of a collision object, see the module's documentation.
const COLLISION_OBJECT_SIZE: u64 = 36;
/// The bytes of a billboard, its texture coordinates and whether it is rotated.
const BILLBOARD_SIZE: u64 = 16 + 1;
/// The bytes of a vertex of the billboards' cutout, 2 floats.
const CUTOUT_VERTEX_SIZE: u64 = 8;
/// The bytes of the horizontal billboard, see the module's documentation.
const HORIZONTAL_BILLBOARD_SIZE: u64 = 84;
/// The bytes of the custom data, see the module's documentation.
const CUSTOM_DATA_SIZE: u64 = 20;
/// The bytes of a render state, see the module's documentation.
const RENDER_STATE_SIZE: usize = 680;
/// The bytes of a LOD in the geometry's table, see the module's documentation.
const LOD_ENTRY_SIZE: usize = 24;
/// The bytes of a draw call, see the module's documentation.
const DRAW_CALL_SIZE: usize = 40;
/// The bytes of a bone, see the module's documentation.
const BONE_SIZE: u64 = 48;
/// Where a render state's position descriptor starts, see the module's documentation.
const POSITION_DESCRIPTOR: usize = 13 * 33;
/// Where a render state's vertex stride is, a byte.
const STRIDE_OFFSET: usize = 663;
/// Where a render state's user string's index is, a u32.
const USER_STRING_OFFSET: usize = 672;
/// What starts the user string of the foliage's hull, see the module's documentation.
const HULL_TAG: &str = "COLLISIO";
/// The user string of the trunk, not drawn, see the module's documentation.
const TRUNK_TAG: &str = "SOLID";


/// See the module's documentation.
#[derive(Debug, Clone, Default)]
pub struct SpeedTree {
    /// Its box, minimum then maximum, in its own frame, Y up.
    pub bounds: [Vec3; 2],
    /// The triangles of its foliage's hull, in its own frame, of its most detailed LOD:
    /// none for a tree without foliage.
    pub hull: Vec<[Vec3; 3]>,
    /// The triangles it draws, its leaves', branches' and bark's, in its own frame, of
    /// its most detailed LOD.
    pub drawn: Vec<[Vec3; 3]>,
    /// The triangles of its trunk, in its own frame, of its most detailed LOD: tetrahedra
    /// stacked up its curve to the crown, none for most bushes and young trees.
    pub trunk: Vec<[Vec3; 3]>,
}

/// A render state, as far as [`SpeedTree`] needs it.
#[derive(Debug)]
struct SrtRenderState {
    /// Whether its vertices' positions are half floats, else floats.
    half: bool,
    /// The offsets of its vertices' positions' components, in a vertex.
    position: [usize; 3],
    /// The bytes of each of its vertices.
    stride: usize,
    /// What its geometry is, by its user string.
    part: SrtPart,
}

/// What a render state's geometry is, see the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SrtPart {
    /// The foliage's hull, not drawn.
    Hull,
    /// The trunk, not drawn.
    Trunk,
    /// What is drawn.
    Drawn,
}

/// A draw call, as far as [`SpeedTree`] needs it.
#[derive(Debug)]
struct SrtDrawCall {
    /// Its render state's index.
    state: usize,
    vertices: usize,
    indices: usize,
    /// Whether its indices are u32s, else u16s.
    wide: bool,
}

impl SpeedTree {

    /// Load the model of this `.srt` path, see [`Self::read`].
    pub fn load(fs: &ResFilesystem, path: &str) -> io::Result<Self> {
        let mut data = Vec::new();
        fs.read(path)?.read_to_end(&mut data)?;
        Self::read(&data)
    }

    /// Read a model from a `.srt` file's bytes, see the module's documentation.
    pub fn read(data: &[u8]) -> io::Result<Self> {

        let mut cursor = Cursor::new(data);
        let mut version = [0; 16];
        cursor.read_exact(&mut version)?;
        if !version.starts_with(SRT_MAGIC) {
            return Err(invalid("not a SpeedTree 6 file"));
        }
        let mut platform = [0; 4];
        cursor.read_exact(&mut platform)?;
        if platform[0] != 0 {
            return Err(invalid("not little-endian"));
        }

        let bounds = [read_vec3(&mut cursor)?, read_vec3(&mut cursor)?];
        skip(&mut cursor, LOD_DISTANCES_SIZE + WIND_SIZE)?;

        let strings = read_strings(&mut cursor)?;
        let objects = cursor.read_u32::<LE>()?;
        skip(&mut cursor, u64::from(objects) * COLLISION_OBJECT_SIZE)?;
        skip_billboards(&mut cursor)?;
        skip(&mut cursor, CUSTOM_DATA_SIZE)?;

        let states = read_render_states(&mut cursor, &strings)?;
        let draw_calls = read_draw_calls(&mut cursor)?;

        // The most detailed LOD's draw calls' vertices come first.
        let mut hull = Vec::new();
        let mut drawn = Vec::new();
        let mut trunk = Vec::new();
        for draw_call in draw_calls {
            let state = states.get(draw_call.state)
                .ok_or_else(|| invalid("a draw call of no render state"))?;
            let vertices = take(&mut cursor, draw_call.vertices * state.stride)?;
            let index_size = if draw_call.wide { 4 } else { 2 };
            let indices = take(&mut cursor, draw_call.indices * index_size)?;
            align(&mut cursor)?;
            match state.part {
                SrtPart::Hull => state.triangles(vertices, indices, draw_call.wide, &mut hull)?,
                SrtPart::Drawn => state.triangles(vertices, indices, draw_call.wide, &mut drawn)?,
                SrtPart::Trunk => state.triangles(vertices, indices, draw_call.wide, &mut trunk)?,
            }
        }

        Ok(Self {
            bounds,
            hull,
            drawn,
            trunk,
        })

    }

}

impl SrtRenderState {

    /// Read a render state from its bytes, its user string from these.
    fn read(block: &[u8], strings: &[String]) -> Self {

        let descriptor = &block[POSITION_DESCRIPTOR..];
        let position = [
            usize::from(descriptor[9]),
            usize::from(descriptor[10]),
            usize::from(descriptor[11]),
        ];

        let user = word(block, USER_STRING_OFFSET / 4);
        let tag = strings.get(user as usize).map(String::as_str).unwrap_or_default().trim();
        let part = if tag.starts_with(HULL_TAG) {
            SrtPart::Hull
        } else if tag == TRUNK_TAG {
            SrtPart::Trunk
        } else {
            SrtPart::Drawn
        };

        Self {
            half: descriptor[0] == 1,
            position,
            stride: usize::from(block[STRIDE_OFFSET]),
            part,
        }

    }

    /// Push the triangles of a draw call of it, these its vertices and indices, u32s if
    /// `wide`, into `out`.
    fn triangles(&self, vertices: &[u8], indices: &[u8], wide: bool, out: &mut Vec<[Vec3; 3]>) -> io::Result<()> {

        let index_size = if wide { 4 } else { 2 };
        for triangle in indices.chunks_exact(3 * index_size) {
            out.push([
                self.corner(vertices, &triangle[..index_size])?,
                self.corner(vertices, &triangle[index_size..][..index_size])?,
                self.corner(vertices, &triangle[2 * index_size..])?,
            ]);
        }
        Ok(())

    }

    /// The position of the vertex of this index, a u16 or a u32 by its length, among
    /// these vertices of it.
    fn corner(&self, vertices: &[u8], index: &[u8]) -> io::Result<Vec3> {

        let index = match *index {
            [low, high] => usize::from(u16::from_le_bytes([low, high])),
            _ => u32::from_le_bytes(index.try_into().unwrap()) as usize,
        };

        let vertex = vertices.get(index * self.stride..)
            .and_then(|vertex| vertex.get(..self.stride))
            .ok_or_else(|| invalid("an index past the vertices"))?;
        Ok(self.position(vertex))

    }

    /// The position of a vertex of it, of these bytes.
    fn position(&self, vertex: &[u8]) -> Vec3 {
        Vec3::from_array(self.position.map(|offset| {
            if self.half {
                half_float(u16::from_le_bytes([vertex[offset], vertex[offset + 1]]))
            } else {
                f32::from_le_bytes(vertex[offset..][..4].try_into().unwrap())
            }
        }))
    }

}

impl SrtDrawCall {

    /// Read a draw call from its bytes.
    fn read(block: &[u8]) -> Self {
        Self {
            state: word(block, 2) as usize,
            vertices: word(block, 3) as usize,
            indices: word(block, 6) as usize,
            wide: word(block, 7) & 0xFF != 0,
        }
    }

}

/// Read 3 floats.
fn read_vec3(cursor: &mut Cursor<&[u8]>) -> io::Result<Vec3> {
    Ok(Vec3::new(
        cursor.read_f32::<LE>()?,
        cursor.read_f32::<LE>()?,
        cursor.read_f32::<LE>()?,
    ))
}

/// Skip this many bytes, then align to 4.
fn skip(cursor: &mut Cursor<&[u8]>, bytes: u64) -> io::Result<()> {
    cursor.seek(SeekFrom::Current(bytes as i64))?;
    align(cursor)
}

/// Skip to the next multiple of 4 bytes, unless there. Past the end is an error.
fn align(cursor: &mut Cursor<&[u8]>) -> io::Result<()> {
    let at = cursor.position().next_multiple_of(4);
    if at > cursor.get_ref().len() as u64 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    cursor.set_position(at);
    Ok(())
}

/// Read the string table, see the module's documentation.
fn read_strings(cursor: &mut Cursor<&[u8]>) -> io::Result<Vec<String>> {

    skip(cursor, STRINGS_PREAMBLE_SIZE)?;
    let count = cursor.read_u32::<LE>()?;
    let mut lengths = Vec::new();
    for _ in 0..count {
        cursor.read_u32::<LE>()?;
        lengths.push(cursor.read_u32::<LE>()? as usize);
    }

    let mut strings = Vec::with_capacity(lengths.len());
    for length in lengths {
        let bytes = take(cursor, length)?;
        let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(bytes.len());
        strings.push(String::from_utf8_lossy(&bytes[..end]).into_owned());
    }
    align(cursor)?;
    Ok(strings)

}

/// Skip the billboards, see the module's documentation.
fn skip_billboards(cursor: &mut Cursor<&[u8]>) -> io::Result<()> {

    skip(cursor, 3 * 4)?;
    let billboards = cursor.read_u32::<LE>()?;
    skip(cursor, u64::from(billboards) * BILLBOARD_SIZE)?;

    let vertices = u64::from(cursor.read_u32::<LE>()?);
    let indices = u64::from(cursor.read_u32::<LE>()?);
    if vertices > 0 && indices > 0 {
        skip(cursor, vertices * CUTOUT_VERTEX_SIZE + indices * 2)?;
    }

    skip(cursor, HORIZONTAL_BILLBOARD_SIZE)

}

/// Read the render states, their user strings from these, see the module's
/// documentation: the first set only, the others skipped.
fn read_render_states(cursor: &mut Cursor<&[u8]>, strings: &[String]) -> io::Result<Vec<SrtRenderState>> {

    let count = cursor.read_u32::<LE>()? as usize;
    let second = cursor.read_u32::<LE>()? == 1;
    let third = cursor.read_u32::<LE>()? == 1;
    cursor.read_u32::<LE>()?;

    let states = take(cursor, count * RENDER_STATE_SIZE)?
        .chunks_exact(RENDER_STATE_SIZE)
        .map(|block| SrtRenderState::read(block, strings))
        .collect();

    let sets = 1 + usize::from(second) + usize::from(third);
    take(cursor, (sets - 1) * count * RENDER_STATE_SIZE + sets * RENDER_STATE_SIZE)?;
    Ok(states)

}

/// Read the most detailed LOD's draw calls, the others' skipped, see the module's
/// documentation.
fn read_draw_calls(cursor: &mut Cursor<&[u8]>) -> io::Result<Vec<SrtDrawCall>> {

    let lods = cursor.read_u32::<LE>()? as usize;
    let table = take(cursor, lods * LOD_ENTRY_SIZE)?;

    let mut draw_calls = Vec::new();
    for (index, lod) in table.chunks_exact(LOD_ENTRY_SIZE).enumerate() {
        let blocks = take(cursor, word(lod, 0) as usize * DRAW_CALL_SIZE)?;
        if index == 0 {
            draw_calls.extend(blocks.chunks_exact(DRAW_CALL_SIZE).map(SrtDrawCall::read));
        }
        skip(cursor, u64::from(word(lod, 3)) * BONE_SIZE)?;
    }
    Ok(draw_calls)

}

/// The u32 of this index in these bytes, which must hold it.
fn word(bytes: &[u8], index: usize) -> u32 {
    u32::from_le_bytes(bytes[index * 4..][..4].try_into().unwrap())
}

/// The next `length` bytes.
fn take<'a>(cursor: &mut Cursor<&'a [u8]>, length: usize) -> io::Result<&'a [u8]> {
    let data: &'a [u8] = cursor.get_ref();
    let start = cursor.position() as usize;
    let bytes = data.get(start..start + length).ok_or(io::ErrorKind::UnexpectedEof)?;
    cursor.set_position((start + length) as u64);
    Ok(bytes)
}

/// The value of an IEEE 754 half float of these bits.
fn half_float(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1F);
    let fraction = f32::from(bits & 0x3FF);
    match exponent {
        0 => sign * fraction * 2.0f32.powi(-24),
        0x1F if fraction == 0.0 => sign * f32::INFINITY,
        0x1F => f32::NAN,
        _ => sign * (1.0 + fraction / 1024.0) * 2.0f32.powi(exponent - 15),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn reads_half_floats() {
        assert_eq!(half_float(0x3C00), 1.0);
        assert_eq!(half_float(0xC000), -2.0);
        assert_eq!(half_float(0x3555), 0.333_251_95);
        assert_eq!(half_float(0x0001), 2.0f32.powi(-24));
        assert_eq!(half_float(0x7C00), f32::INFINITY);
    }

}
