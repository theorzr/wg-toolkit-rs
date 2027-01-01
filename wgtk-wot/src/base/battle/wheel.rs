//! How a vehicle's general wheels steer and roll, as its clients are given it, see [`wheels_motion`].

use std::f32::consts::PI;

use crate::res::item_def::GeneralWheels;

use super::vehicle::MOVING_SPEED;
use super::physics::Hull;


/// The fastest a wheel rolls as `wheelsScroll` packs it, in m/s, either way.
const WHEEL_SCROLL_MAX: f32 = 25.0;

/// How its general wheels steer and roll, as `steeringAngles` and `wheelsScroll` pack
/// them: those that steer, pointing where they go on the circle they steer it on,
/// `Hull::wheels_steer`, or, a chassis turning on the spot, as the hull turns, its
/// curvature its turning over its speed, straight under [`MOVING_SPEED`], see
/// [`GeneralWheels::angle`], by [`pack_wheel_steering`]; and each rolling as fast as its
/// centre goes along its heading, by [`pack_wheel_scroll`].
///
/// ```text
///   a wheel at (x, z) of a hull going `speed` ahead, `slide` right, turning `yaw_rate`
///   to the right, moves (slide + z · yaw_rate, speed - x · yaw_rate): to the right, and
///   ahead; turned δ, it rolls at right · sin δ + ahead · cos δ
/// ```
pub fn wheels_motion(hull: &Hull, wheels: &GeneralWheels) -> (Vec<u8>, Vec<u8>) {

    let curvature = if !wheels.turns_on_spot {
        wheels.curvature(hull.wheels_steer)
    } else if hull.speed.abs() < MOVING_SPEED {
        0.0
    } else {
        let tightest = wheels.turning(true);
        (hull.yaw_rate / hull.speed).clamp(-tightest, tightest)
    };

    let mut steering = Vec::new();
    let mut scroll = Vec::new();
    for wheel in wheels.all() {
        let right = hull.slide + wheel.center.z * hull.yaw_rate;
        let ahead = hull.speed - wheel.center.x * hull.yaw_rate;
        let angle = wheels.angle(wheel, curvature);
        if wheel.steers {
            steering.push(pack_wheel_steering(angle));
        }
        scroll.push(pack_wheel_scroll(right * angle.sin() + ahead * angle.cos()));
    }

    (steering, scroll)

}

/// A wheel's steering, in radians, positive to the right, as the client's
/// `WoT.unpackWheelSteering` reads it: over ±π/2, 0 at 127.5.
fn pack_wheel_steering(angle: f32) -> u8 {
    (angle * 255.0 / PI + 127.5).round().clamp(0.0, 255.0) as u8
}

/// A wheel's speed along its heading, in m/s, as the client's `WoT.unpackWheelScroll`
/// reads it: over ±25 m/s, 0 at 127.
fn pack_wheel_scroll(speed: f32) -> u8 {
    (speed * 127.5 / WHEEL_SCROLL_MAX + 127.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::base::battle::physics::fixture::chieftain_mobility;
    use crate::res::item_def::GeneralWheel;

    use super::*;

    #[test]
    fn packs_wheels_as_the_client_reads_them() {

        // As the client's `WoT.packWheelSteering` and `WoT.packWheelScroll` pack them.
        assert_eq!([0.0, 1.0, -1.0, 0.1, 0.5].map(pack_wheel_steering), [128, 209, 46, 136, 168]);
        assert_eq!([0.0, 1.0, -1.0, 10.0, 0.1].map(pack_wheel_scroll), [127, 132, 122, 178, 128]);

    }

    #[test]
    fn steers_its_wheels_where_they_go() {

        // Six wheels, those in front and behind steering, the rear ones against the front
        // ones, 15° at their lock.
        let wheels = GeneralWheels::new(&[
            wheel(-1.1, -2.0, -15.0, -5.0),
            wheel(1.1, -2.0, -15.0, -5.0),
            wheel(-1.1, 0.0, 0.0, 0.0),
            wheel(1.1, 0.0, 0.0, 0.0),
            wheel(-1.1, 2.0, 15.0, 5.0),
            wheel(1.1, 2.0, 15.0, 5.0),
        ], false);
        let mut hull = Hull::new(Vec3::ZERO, Vec3::ZERO, chieftain_mobility());

        // Straight.
        let (steering, scroll) = wheels_motion(&hull, &wheels);
        assert!(steering.iter().all(|&steering| steering == pack_wheel_steering(0.0)), "{steering:?}");
        assert!(scroll.iter().all(|&scroll| scroll == 127), "{scroll:?}");

        // Turning right on its tightest circle: those in front steer right, the inner
        // right one at its lock, more than the outer left one; those behind left; the
        // right wheels roll slower.
        hull.speed = 5.0;
        hull.wheels_steer = wheels.steering(true);
        hull.yaw_rate = 5.0 * wheels.turning(true);
        let (steering, scroll) = wheels_motion(&hull, &wheels);
        assert_eq!(steering[3], pack_wheel_steering(15f32.to_radians()));
        assert!(steering[2] > 128 && steering[2] < steering[3], "{steering:?}");
        assert!(steering[0] < 127 && steering[1] < steering[0], "{steering:?}");
        assert!(scroll[0] > scroll[1] && scroll[2] > scroll[3] && scroll[4] > scroll[5], "{scroll:?}");

        // Backing up so, its hull turning left, they steer as they did, and all roll
        // backward.
        hull.speed = -5.0;
        hull.yaw_rate = -5.0 * wheels.turning(true);
        let (backing, scroll) = wheels_motion(&hull, &wheels);
        assert_eq!(backing, steering);
        assert!(scroll.iter().all(|&scroll| scroll < 127), "{scroll:?}");

    }

    /// A wheel `x` metres right and `z` ahead, 0.6 m up and as wide, its axle's lock and
    /// how far it steers driving, in degrees, steering if any.
    fn wheel(x: f32, z: f32, lock: f32, on_move: f32) -> GeneralWheel {
        GeneralWheel {
            center: Vec3::new(x, 0.6, z),
            radius: 0.6,
            width: 0.35,
            steers: lock != 0.0,
            lock: lock.to_radians(),
            on_move: on_move.to_radians(),
            rises: false,
        }
    }

}
