//! Packed position/direction types used by [`crate::app::client::element`]'s
//! `AVATAR_UPDATE_*` and `CreateEntity` elements. They are directly under [`crate::app`]
//! rather than under `client` since several applications share these formats, such as
//! [`crate::app::cell::element`]. Their bits are packed most significant first, see
//! [`super::bit`].

use std::io::{self, Read, Write};
use std::f32::consts::PI;

use glam::Vec3;

use crate::util::io::{WgReadExt, WgWriteExt};
use crate::net::codec::SimpleCodec;

use super::bit::{BitReader, BitWriter};


/// Exponent bits for `x`/`z`, in both [`PackedXyz`] and [`PackedXz`].
///
/// A packed position is a few small floats, each a sign bit, then an exponent, then a
/// mantissa. Their sizes fill the field exactly: 48 bits for [`PackedXyz`], 24 for
/// [`PackedXz`]. Both use the same exponent for `x` and `z`, but each its own mantissa.
///
/// The engine is built with these sizes, and a new version of the game may have others: the
/// entities then move by wrong distances, without any error. Those to try are the ones that
/// still fill the field, and a vehicle's packed positions have to follow its detailed ones.
pub const EXPONENT_BITS_XZ: u32 = 4;
/// Mantissa bits for `x`/`z` in [`PackedXz`].
pub const XZ_MANTISSA_BITS_XZ: u32 = 7;
/// Mantissa bits for `x`/`z` in [`PackedXyz`].
pub const XYZ_MANTISSA_BITS_XZ: u32 = 12;
/// Exponent bits for `y` in [`PackedXyz`].
pub const XYZ_EXPONENT_BITS_Y: u32 = 4;
/// Mantissa bits for `y` in [`PackedXyz`].
pub const XYZ_MANTISSA_BITS_Y: u32 = 9;


/// Pack a float in fewer bits: its sign, its exponent, then its mantissa, rounded. 2 is
/// added to its absolute value first, so that the exponent is never negative, zero included.
/// One too large is held to the largest. See [`unpack_float`] for the inverse.
///
/// The exponent and the mantissa are taken as a single number, how many steps the float is
/// above 2, as the bits of positive floats are in the same order as their values: rounding
/// it carries from the mantissa to the exponent by itself.
fn pack_float(value: f32, exponent_bits: u32, mantissa_bits: u32, writer: &mut BitWriter) {

    let dropped_bits = f32::MANTISSA_DIGITS - 1 - mantissa_bits;
    let half_step = 1 << (dropped_bits - 1);
    let largest = (1 << (exponent_bits + mantissa_bits)) - 1;

    let above_two = (value.abs() + 2.0).to_bits() - 2.0f32.to_bits();
    let steps = (above_two + half_step) >> dropped_bits;

    writer.add(1, value.is_sign_negative() as u32);
    writer.add(exponent_bits + mantissa_bits, steps.min(largest));

}

/// Inverse of [`pack_float`].
fn unpack_float(reader: &mut BitReader, exponent_bits: u32, mantissa_bits: u32) -> f32 {

    let sign = if reader.get(1) == 1 { -1.0f32 } else { 1.0 };
    let steps = reader.get(exponent_bits + mantissa_bits);

    let above_two = steps << (f32::MANTISSA_DIGITS - 1 - mantissa_bits);
    let magnitude = f32::from_bits(2.0f32.to_bits() + above_two) - 2.0;

    magnitude.copysign(sign)

}

/// Round a position to whole metres, giving the base that subsequent *relative* volatile
/// updates are measured from.
///
/// A half is rounded up, `-2.5` to `-2`, as the client does, where [`f32::round`] rounds it
/// away from zero, to `-3`: both sides must agree on the base.
pub fn calculate_reference_position(pos: Vec3) -> Vec3 {
    Vec3::new(
        (pos.x + 0.5).floor(),
        (pos.y + 0.5).floor(),
        (pos.z + 0.5).floor(),
    )
}

/// Pack an angle in `[-pi, pi)` into a signed byte.
fn angle_to_i8(angle: f32) -> i8 {
    ((angle * 128.0 / PI + 0.5).floor() as i32) as i8
}

fn i8_to_angle(compressed: i8) -> f32 {
    f32::from(compressed) * (PI / 128.0)
}

/// Pack an angle in `[-pi/2, pi/2)` into a signed byte, twice as fine as [`angle_to_i8`]:
/// used for a pitch.
fn half_angle_to_i8(angle: f32) -> i8 {
    ((angle * 254.0 / PI + 0.5).floor().clamp(-128.0, 127.0) as i32) as i8
}

fn i8_to_half_angle(compressed: i8) -> f32 {
    f32::from(compressed) * (PI / 254.0)
}

/// A position packed into 6 bytes: 4 exponent + 12 mantissa bits for `x`/`z`, 4 exponent + 9
/// mantissa bits for `y`, each after a sign bit. Used by the `FullPos` family of
/// `AVATAR_UPDATE_*` elements.
///
/// `CreateEntity` doesn't use this compressed form -- its own position is a plain
/// unpacked [`Vec3`].
#[derive(Debug, Clone, Copy)]
pub struct PackedXyz(pub [u8; 6]);

impl PackedXyz {

    /// Decode into `(x, y, z)`: an **offset** from the entity's reference position, not a
    /// world coordinate. `x`/`z` are in metres once scaled by `xz_scale` (the space's
    /// `CreateCellPlayer::packed_xz_scale`); `y` is in metres, unscaled.
    ///
    /// All three components still need the reference position added, `y` included: it is the
    /// connection's, or zero when the entity is riding a vehicle, positions then being
    /// relative to the vehicle.
    ///
    /// The proxy's `PositionTracker` maintains that reference from
    /// [`RelativePositionReference`]/[`RelativePosition`] and the detailed-position
    /// messages; see [`calculate_reference_position`].
    ///
    /// [`RelativePositionReference`]: crate::app::client::element::RelativePositionReference
    /// [`RelativePosition`]: crate::app::client::element::RelativePosition
    pub fn unpack(&self, xz_scale: f32) -> Vec3 {
        let mut reader = BitReader::new(&self.0);
        let x = unpack_float(&mut reader, EXPONENT_BITS_XZ, XYZ_MANTISSA_BITS_XZ) * xz_scale;
        let z = unpack_float(&mut reader, EXPONENT_BITS_XZ, XYZ_MANTISSA_BITS_XZ) * xz_scale;
        let y = unpack_float(&mut reader, XYZ_EXPONENT_BITS_Y, XYZ_MANTISSA_BITS_Y);
        Vec3::new(x, y, z)
    }

    /// Inverse of [`Self::unpack`]: `offset` is from the reference position, its `x` and `z`
    /// divided by `xz_scale` before packing.
    pub fn pack(offset: Vec3, xz_scale: f32) -> Self {
        let mut data = [0u8; 6];
        let mut writer = BitWriter::new(&mut data);
        pack_float(offset.x / xz_scale, EXPONENT_BITS_XZ, XYZ_MANTISSA_BITS_XZ, &mut writer);
        pack_float(offset.z / xz_scale, EXPONENT_BITS_XZ, XYZ_MANTISSA_BITS_XZ, &mut writer);
        pack_float(offset.y, XYZ_EXPONENT_BITS_Y, XYZ_MANTISSA_BITS_Y, &mut writer);
        Self(data)
    }

}

impl SimpleCodec for PackedXyz {
    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_all(&self.0)
    }
    fn read(read: &mut dyn Read) -> io::Result<Self> {
        let mut data = [0; 6];
        read.read_exact(&mut data)?;
        Ok(Self(data))
    }
}

/// A ground position packed into 3 bytes: 4 exponent + 7 mantissa bits for `x` and `z`, each
/// after a sign bit. Used by the `OnGround` family of `AVATAR_UPDATE_*` elements: only the
/// horizontal offset is sent on the wire, `y` comes from the terrain at that point.
///
/// It has fewer mantissa bits than [`PackedXyz`], so is less precise.
#[derive(Debug, Clone, Copy)]
pub struct PackedXz(pub [u8; 3]);

impl PackedXz {

    /// Decode into `(dx, dz)`, offsets in metres from the entity's tracked reference
    /// position scaled by `xz_scale` -- see [`PackedXyz::unpack`].
    pub fn unpack(&self, xz_scale: f32) -> (f32, f32) {
        let mut reader = BitReader::new(&self.0);
        let x = unpack_float(&mut reader, EXPONENT_BITS_XZ, XZ_MANTISSA_BITS_XZ) * xz_scale;
        let z = unpack_float(&mut reader, EXPONENT_BITS_XZ, XZ_MANTISSA_BITS_XZ) * xz_scale;
        (x, z)
    }

    /// Inverse of [`Self::unpack`].
    pub fn pack(dx: f32, dz: f32, xz_scale: f32) -> Self {
        let mut data = [0u8; 3];
        let mut writer = BitWriter::new(&mut data);
        pack_float(dx / xz_scale, EXPONENT_BITS_XZ, XZ_MANTISSA_BITS_XZ, &mut writer);
        pack_float(dz / xz_scale, EXPONENT_BITS_XZ, XZ_MANTISSA_BITS_XZ, &mut writer);
        Self(data)
    }

}

impl SimpleCodec for PackedXz {
    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_all(&self.0)
    }
    fn read(read: &mut dyn Read) -> io::Result<Self> {
        let mut data = [0; 3];
        read.read_exact(&mut data)?;
        Ok(Self(data))
    }
}

/// Yaw, pitch and roll, each packed into one byte.
#[derive(Debug, Clone, Copy)]
pub struct PackedYawPitchRoll(pub [u8; 3]);

impl PackedYawPitchRoll {

    /// Decode into `(yaw, pitch, roll)` radians. `half_pitch` selects whether pitch was
    /// packed over `[-pi/2, pi/2)` (`true`) or the full `[-pi, pi)` range (`false`).
    pub fn unpack(&self, half_pitch: bool) -> (f32, f32, f32) {
        let yaw = i8_to_angle(self.0[0] as i8);
        let pitch = if half_pitch { i8_to_half_angle(self.0[1] as i8) } else { i8_to_angle(self.0[1] as i8) };
        let roll = i8_to_angle(self.0[2] as i8);
        (yaw, pitch, roll)
    }

    /// Inverse of [`Self::unpack`].
    pub fn pack(yaw: f32, pitch: f32, roll: f32, half_pitch: bool) -> Self {
        let pitch = if half_pitch { half_angle_to_i8(pitch) } else { angle_to_i8(pitch) };
        Self([angle_to_i8(yaw) as u8, pitch as u8, angle_to_i8(roll) as u8])
    }

}

impl SimpleCodec for PackedYawPitchRoll {
    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_all(&self.0)
    }
    fn read(read: &mut dyn Read) -> io::Result<Self> {
        let mut data = [0; 3];
        read.read_exact(&mut data)?;
        Ok(Self(data))
    }
}

/// A direction as entity creations carry it, see `CreateEntity::direction`, and
/// the `FullPosYawPitchRoll` position updates, their 3 direction bytes and the one
/// after: four bytes of bit fields, most significant first, each signed.
///
/// ```text
///   byte   0          1           2          3
///          yyyyyyyy   yyyp pppp   pppppp rr  rrrrrrrr
///   yaw    11 bits over [-π, π)
///   pitch  11 bits over [-π, π) in creations, over [-π/2, π/2) in updates
///   roll   10 bits over [-π, π)
/// ```
///
/// A creation's pitch is over the full turn, and an update's over half of it, twice as
/// fine: `half_pitch` selects which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackedCreationYawPitchRoll(pub [u8; 4]);

impl PackedCreationYawPitchRoll {

    /// Decode into `(yaw, pitch, roll)` radians, its pitch over half a turn if
    /// `half_pitch`, see the type's documentation.
    pub fn unpack(&self, half_pitch: bool) -> (f32, f32, f32) {
        let bits = u32::from_be_bytes(self.0);
        (
            f32::from(signed(bits >> 21, 11)) * PI / 1024.0,
            f32::from(signed(bits >> 10, 11)) * pitch_unit(half_pitch),
            f32::from(signed(bits, 10)) * PI / 512.0,
        )
    }

    /// Inverse of [`Self::unpack`], each angle rounded, and held within its range.
    pub fn pack(yaw: f32, pitch: f32, roll: f32, half_pitch: bool) -> Self {
        let yaw = (yaw.sin().atan2(yaw.cos()) * 1024.0 / PI).round().clamp(-1024.0, 1023.0) as i32;
        let pitch = (pitch.sin().atan2(pitch.cos()) / pitch_unit(half_pitch)).round().clamp(-1024.0, 1023.0) as i32;
        let roll = (roll.sin().atan2(roll.cos()) * 512.0 / PI).round().clamp(-512.0, 511.0) as i32;
        let bits = (yaw as u32 & 0x7ff) << 21 | (pitch as u32 & 0x7ff) << 10 | (roll as u32 & 0x3ff);
        Self(bits.to_be_bytes())
    }

}

impl SimpleCodec for PackedCreationYawPitchRoll {
    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_all(&self.0)
    }
    fn read(read: &mut dyn Read) -> io::Result<Self> {
        let mut data = [0; 4];
        read.read_exact(&mut data)?;
        Ok(Self(data))
    }
}

/// The angle of one unit of an 11-bit pitch, over half a turn if `half_pitch`, else over a
/// full turn.
fn pitch_unit(half_pitch: bool) -> f32 {
    if half_pitch { PI / 2.0 / 1023.0 } else { PI / 1024.0 }
}

/// A two's complement number of `len` bits, the low bits of `bits`.
fn signed(bits: u32, len: u32) -> i16 {
    ((bits << (32 - len)) as i32 >> (32 - len)) as i16
}

/// Yaw and pitch each packed into one byte, both full-range.
#[derive(Debug, Clone, Copy)]
pub struct PackedYawPitch(pub [u8; 2]);

impl PackedYawPitch {

    /// Decode into `(yaw, pitch)` radians.
    pub fn unpack(&self) -> (f32, f32) {
        (i8_to_angle(self.0[0] as i8), i8_to_angle(self.0[1] as i8))
    }

    /// Inverse of [`Self::unpack`].
    pub fn pack(yaw: f32, pitch: f32) -> Self {
        Self([angle_to_i8(yaw) as u8, angle_to_i8(pitch) as u8])
    }

}

impl SimpleCodec for PackedYawPitch {
    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_all(&self.0)
    }
    fn read(read: &mut dyn Read) -> io::Result<Self> {
        let mut data = [0; 2];
        read.read_exact(&mut data)?;
        Ok(Self(data))
    }
}

/// Yaw packed into one byte, full-range, see [`PackedYawPitchRoll`].
#[derive(Debug, Clone, Copy)]
pub struct PackedYaw(pub u8);

impl PackedYaw {

    /// Decode into radians.
    pub fn unpack(&self) -> f32 {
        i8_to_angle(self.0 as i8)
    }

    /// Inverse of [`Self::unpack`].
    pub fn pack(yaw: f32) -> Self {
        Self(angle_to_i8(yaw) as u8)
    }

}

impl SimpleCodec for PackedYaw {
    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_u8(self.0)
    }
    fn read(read: &mut dyn Read) -> io::Result<Self> {
        Ok(Self(read.read_u8()?))
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creation_directions_read_as_captured() {

        // Captured creations, and the yaw, pitch and roll of the same vehicles' next
        // detailed updates, within 0.07 s: each read within a couple of units of them.
        let captured = [
            ([112, 224, 0, 5], (2.771_357_5, 0.000_856_454_1, 0.031_150_006)),
            ([122, 95, 240, 0], (3.0, -0.0134, 0.0015)),
            ([11, 128, 24, 0], (0.2817, 0.0189, 0.0008)),
        ];
        for (bytes, (yaw, pitch, roll)) in captured {
            let packed = PackedCreationYawPitchRoll(bytes);
            let (read_yaw, read_pitch, read_roll) = packed.unpack(false);
            assert!((read_yaw - yaw).abs() < PI / 1024.0, "{bytes:?} yaw {read_yaw} for {yaw}");
            assert!((read_pitch - pitch).abs() < PI / 1024.0, "{bytes:?} pitch {read_pitch} for {pitch}");
            assert!((read_roll - roll).abs() < PI / 512.0, "{bytes:?} roll {read_roll} for {roll}");
            assert_eq!(PackedCreationYawPitchRoll::pack(read_yaw, read_pitch, read_roll, false), packed);
        }

        // A captured update of a vehicle driving, rolled a little left: its roll's first
        // bits set, a few degrees below zero, not half a turn.
        let (_, pitch, roll) = PackedCreationYawPitchRoll([36, 63, 159, 215]).unpack(true);
        assert!(pitch.abs() < 0.1 && roll < 0.0 && roll > -0.3, "pitch {pitch} roll {roll}");

        // A turn, negative pitches and rolls, a small pitch beside its roll, an odd yaw
        // beside a level pitch.
        let packed = PackedCreationYawPitchRoll::pack(-2.0, -0.3, -0.1, false);
        let (yaw, pitch, roll) = packed.unpack(false);
        assert!((yaw + 2.0).abs() < 0.002 && (pitch + 0.3).abs() < 0.002 && (roll + 0.1).abs() < 0.004, "{packed:?}");
        let (_, pitch, roll) = PackedCreationYawPitchRoll::pack(-0.73, 0.02, 0.03, false).unpack(false);
        assert!((pitch - 0.02).abs() < 0.002 && (roll - 0.03).abs() < 0.004, "pitch {pitch} roll {roll}");
        let (yaw, pitch, roll) = PackedCreationYawPitchRoll::pack(PI / 1024.0, 0.0, 0.0, false).unpack(false);
        assert!((yaw - PI / 1024.0).abs() < 1e-6 && pitch == 0.0 && roll == 0.0, "{yaw} {pitch} {roll}");

    }

    #[test]
    fn update_pitches_are_over_half_a_turn() {

        // In the captured drives, vehicles climbing at 0.3 rad (from their packed positions)
        // carry pitches of about -195 units, 0.3 rad over half a turn; nosing up is a
        // negative pitch.
        let packed = PackedCreationYawPitchRoll::pack(1.0, -0.3, 0.05, true);
        let bits = u32::from_be_bytes(packed.0);
        assert_eq!(signed(bits >> 10, 11), -195);
        let (yaw, pitch, roll) = packed.unpack(true);
        assert!((yaw - 1.0).abs() < 0.002 && (pitch + 0.3).abs() < 0.001 && (roll - 0.05).abs() < 0.004, "{packed:?}");

    }

    #[test]
    fn full_positions_read_as_captured() {

        // A vehicle's first update once spotted, from the reference position before it,
        // in the captured space's scale: 0.2 s from its creation at
        // (-297.35, 3.54, 27.68), driving back at about 6 m/s.
        let packed = PackedXyz([242, 220, 187, 23, 130, 193]);
        let position = Vec3::new(42.0, 0.0, -417.0) + packed.unpack(0.007_644_442);
        assert!(position.distance(Vec3::new(-297.35, 3.54, 27.68)) < 1.5, "{position}");
        assert_eq!(PackedXyz::pack(packed.unpack(0.007_644_442), 0.007_644_442).0, packed.0);

    }

    #[test]
    fn xyz_roundtrip() {
        for &(x, y, z) in &[(0.0f32, 0.0f32, 0.0f32), (12.34, -5.6, 78.9), (-100.0, 30.0, -0.001), (509.9, 511.9, -509.9)] {
            let scale = 1.0f32;
            let packed = PackedXyz::pack(Vec3::new(x, y, z), scale);
            let unpacked = packed.unpack(scale);
            assert!((unpacked.x - x).abs() < tolerance(x), "x: {} vs {}", unpacked.x, x);
            assert!((unpacked.y - y).abs() < tolerance(y), "y: {} vs {}", unpacked.y, y);
            assert!((unpacked.z - z).abs() < tolerance(z), "z: {} vs {}", unpacked.z, z);
        }
    }

    /// How far a coordinate may be from the one packed. It scales with magnitude: this is
    /// a floating-point-style compression (4-bit exponent + 12-bit mantissa for x/z), so
    /// absolute error roughly doubles per exponent step.
    fn tolerance(value: f32) -> f32 {
        (value.abs() / 256.0).max(0.02)
    }

    #[test]
    fn xz_roundtrip() {
        let packed = PackedXz::pack(12.34, -56.78, 1.0);
        let (x, z) = packed.unpack(1.0);
        assert!((x - 12.34).abs() < 0.05);
        assert!((z - (-56.78)).abs() < 0.05);
    }

    /// The bit allocation must exactly fill the wire widths (6 bytes for `PackedXyz`, 3
    /// for `PackedXz`): a split that leaves slack is wrong.
    #[test]
    fn packed_position_bit_budget_fills_wire_width() {
        let xyz_bits = (1 + EXPONENT_BITS_XZ + XYZ_MANTISSA_BITS_XZ) * 2
            + (1 + XYZ_EXPONENT_BITS_Y + XYZ_MANTISSA_BITS_Y);
        assert_eq!(xyz_bits, 48, "PackedXyz must be exactly 6 bytes");
        assert_eq!(xyz_bits % 8, 0, "PackedXyz must fill whole bytes");

        let xz_bits = (1 + EXPONENT_BITS_XZ + XZ_MANTISSA_BITS_XZ) * 2;
        assert_eq!(xz_bits, 24, "PackedXz must be exactly 3 bytes");
        assert_eq!(xz_bits % 8, 0, "PackedXz must fill whole bytes");

        // And the codecs' buffers must agree with those budgets.
        assert_eq!(PackedXyz([0; 6]).0.len() * 8, xyz_bits as usize);
        assert_eq!(PackedXz([0; 3]).0.len() * 8, xz_bits as usize);
    }

    /// A reference position is rounded as `floor(v + 0.5)`, not as Rust's `f32::round` -- they
    /// part ways on negative halves, which is exactly where a silent drift bug would hide.
    #[test]
    fn reference_position_rounds_half_up() {
        let r = calculate_reference_position(Vec3::new(-2.5, 2.5, 0.49));
        assert_eq!(r.x, -2.0, "half-up, not away-from-zero (f32::round gives -3)");
        assert_eq!(r.y, 3.0);
        assert_eq!(r.z, 0.0);
        assert_ne!(r.x, (-2.5f32).round(), "must differ from f32::round here");

        let r = calculate_reference_position(Vec3::new(-0.5, 1.4999, -1.5));
        assert_eq!(r.x, 0.0);
        assert_eq!(r.y, 1.0);
        assert_eq!(r.z, -1.0);
    }

    #[test]
    fn ypr_roundtrip_half_pitch() {
        let packed = PackedYawPitchRoll::pack(1.0, 0.5, -2.0, true);
        let (yaw, pitch, roll) = packed.unpack(true);
        assert!((yaw - 1.0).abs() < 0.03, "yaw {yaw}");
        assert!((pitch - 0.5).abs() < 0.03, "pitch {pitch}");
        assert!((roll - (-2.0)).abs() < 0.03, "roll {roll}");
    }

    #[test]
    fn ypr_roundtrip_full_pitch() {
        let packed = PackedYawPitchRoll::pack(1.0, -2.5, 3.0, false);
        let (yaw, pitch, roll) = packed.unpack(false);
        assert!((yaw - 1.0).abs() < 0.03, "yaw {yaw}");
        assert!((pitch - (-2.5)).abs() < 0.03, "pitch {pitch}");
        assert!((roll - 3.0).abs() < 0.03, "roll {roll}");
    }

    #[test]
    fn yaw_pitch_roundtrip() {
        let packed = PackedYawPitch::pack(1.2, -0.7);
        let (yaw, pitch) = packed.unpack();
        assert!((yaw - 1.2).abs() < 0.03, "yaw {yaw}");
        assert!((pitch - (-0.7)).abs() < 0.03, "pitch {pitch}");
    }

    #[test]
    fn yaw_roundtrip() {
        let packed = PackedYaw::pack(-1.5);
        assert!((packed.unpack() - (-1.5)).abs() < 0.03);
    }
}
