//! CGF prefabs, the `.prefab` JSON files a space places whole, see
//! [`Gobj`](super::bin::Gobj), as far as what moves in the space needs them: the
//! collision of their static obstacles. Mountain Pass's bridge is one, in its
//! destruction's scenario.
//!
//! A prefab is a tree of objects, each with its components, keyed by their type, and
//! its children. An object referring to another prefab by its `prefab` path is that
//! prefab's root object, its own `components` overriding the root's field by field,
//! `cgf::TransformComponent/position/x` say. An object flagged `SelfInactive` isn't
//! there until a sequence turns it on, the bridge's destroyed pieces say, nor are its
//! children.
//!
//! An object stops vehicles when the server gives it a `BW::StaticObstacleComponent`:
//! each mesh collider of its `BW::Colliders` is then a model's `.havok` collision, in
//! the object's frame.
//!
//! ```text
//! scenario.prefab ── bridge_complete.prefab ── bridge_normal.prefab ── models
//!   (placed by Gobj)   (position overridden)     │                       ├─ CaucasusBridge_03 ── its .havok
//!                    ├─ plane_crash (SelfInactive, left out)            └─ …
//!                    └─ …
//! ```

use std::io::{self, BufReader};

use glam::{Affine3A, EulerRot, Quat, Vec3};
use serde_json::{Map, Value};

use crate::res::fs::ResFilesystem;


/// How deep prefabs may refer to others, against a loop. Our choice.
const MAX_DEPTH: usize = 16;


/// What of a CGF prefab stops what moves in a space: its static obstacles.
#[derive(Debug, Clone)]
pub struct Prefab {
    /// Its static obstacles, every object of its tree that is one.
    obstacles: Vec<PrefabObstacle>,
}

/// A static obstacle of a prefab: one of its objects' mesh colliders.
#[derive(Debug, Clone)]
pub struct PrefabObstacle {
    /// From its collision's frame to the prefab's.
    transform: Affine3A,
    /// Its collision, a `.havok` resource: its mesh collider's model's.
    collision_path: String,
}

impl Prefab {

    /// Load a prefab, `content/CGFPrefabs/….prefab` say, and those it refers to.
    pub fn load(fs: &ResFilesystem, path: &str) -> io::Result<Self> {
        let mut obstacles = Vec::new();
        let root = Self::read_root(fs, path)?;
        Self::read_object(fs, &root, None, Affine3A::IDENTITY, 0, &mut obstacles)?;
        Ok(Self { obstacles })
    }

    /// Its static obstacles.
    pub fn obstacles(&self) -> &[PrefabObstacle] {
        &self.obstacles
    }

    /// The root object of a prefab's file.
    fn read_root(fs: &ResFilesystem, path: &str) -> io::Result<Value> {

        let file = fs.read(path).map_err(|e| io::Error::new(e.kind(), format!("{path}: {e}")))?;
        let mut prefab: Value = serde_json::from_reader(BufReader::new(file))
            .map_err(|e| invalid(format!("{path}: {e}")))?;

        prefab.get_mut("objects")
            .map(Value::take)
            .ok_or_else(|| invalid(format!("{path}: no objects")))

    }

    /// Read an object of a prefab placed by `parent`, its components overridden by
    /// those of the object referring to its prefab, if it is its root: its static
    /// obstacles, then its children's, unless it is inactive.
    fn read_object(
        fs: &ResFilesystem,
        object: &Value,
        overrides: Option<&Map<String, Value>>,
        parent: Affine3A,
        depth: usize,
        obstacles: &mut Vec<PrefabObstacle>,
    ) -> io::Result<()> {

        if depth > MAX_DEPTH {
            return Err(invalid(format!("prefabs referring to others deeper than {MAX_DEPTH}")));
        }

        let inactive = object.get("flags")
            .and_then(Value::as_array)
            .is_some_and(|flags| flags.iter().any(|flag| flag.as_str() == Some("SelfInactive")));
        if inactive {
            return Ok(());
        }

        let components = object.get("components").and_then(Value::as_object);

        // A reference to another prefab: its root, overridden by this object.
        if let Some(path) = object.get("prefab").and_then(Value::as_str) {
            let root = Self::read_root(fs, path)?;
            return Self::read_object(fs, &root, components, parent, depth + 1, obstacles);
        }

        let transform = parent * Self::object_transform(components, overrides);

        let server_obstacle = components
            .and_then(|components| components.get("BW::StaticObstacleComponent"))
            .is_some_and(|obstacle| !Self::disabled_on_server(obstacle));
        let colliders = components
            .and_then(|components| components.get("BW::Colliders"))
            .and_then(|colliders| colliders.get("colliders"))
            .and_then(Value::as_array)
            .filter(|_| server_obstacle)
            .into_iter()
            .flatten()
            .filter(|collider| collider.get("__ctype__").and_then(Value::as_str) == Some("BW::MeshColliderDesc"))
            .filter_map(|collider| collider.get("__cvalue__")?.get("modelName")?.as_str());

        for model in colliders {
            let collision_path = match model.strip_suffix(".model") {
                Some(stem) => format!("{stem}.havok"),
                None => format!("{model}.havok"),
            };
            obstacles.push(PrefabObstacle { transform, collision_path });
        }

        let children = object.get("children").and_then(Value::as_array).into_iter().flatten();
        for child in children {
            Self::read_object(fs, child, None, transform, depth, obstacles)?;
        }

        Ok(())

    }

    /// An object's transform, from its `cgf::TransformComponent`, overridden field by
    /// field: its position, its rotation in degrees, yaw first, then pitch and roll,
    /// and its scale.
    fn object_transform(components: Option<&Map<String, Value>>, overrides: Option<&Map<String, Value>>) -> Affine3A {

        let mut position = Vec3::ZERO;
        let mut rotation = Vec3::ZERO;
        let mut scale = Vec3::ONE;

        for components in [components, overrides].into_iter().flatten() {

            if let Some(transform) = components.get("cgf::TransformComponent") {
                Self::read_vec3(transform.get("position"), &mut position);
                Self::read_vec3(transform.get("rotation"), &mut rotation);
                Self::read_vec3(transform.get("scale"), &mut scale);
            }

            for (key, value) in components {
                let Some(field) = key.strip_prefix("cgf::TransformComponent/") else { continue };
                let Some(value) = value.as_f64() else { continue };
                let target = match field.split_once('/').map(|(vector, _)| vector) {
                    Some("position") => &mut position,
                    Some("rotation") => &mut rotation,
                    Some("scale") => &mut scale,
                    _ => continue,
                };
                match field.rsplit('/').next() {
                    Some("x") => target.x = value as f32,
                    Some("y") => target.y = value as f32,
                    Some("z") => target.z = value as f32,
                    _ => {}
                }
            }

        }

        let rotation = Quat::from_euler(
            EulerRot::YXZ,
            rotation.y.to_radians(),
            rotation.x.to_radians(),
            rotation.z.to_radians(),
        );
        Affine3A::from_scale_rotation_translation(scale, rotation, position)

    }

    /// Set what a JSON vector, `{ "x": …, "y": …, "z": … }`, gives of a vector.
    fn read_vec3(value: Option<&Value>, vector: &mut Vec3) {
        let Some(value) = value else { return };
        if let Some(x) = value.get("x").and_then(Value::as_f64) {
            vector.x = x as f32;
        }
        if let Some(y) = value.get("y").and_then(Value::as_f64) {
            vector.y = y as f32;
        }
        if let Some(z) = value.get("z").and_then(Value::as_f64) {
            vector.z = z as f32;
        }
    }

    /// Whether a component isn't there on the server, its `disabledDomains` say.
    fn disabled_on_server(component: &Value) -> bool {
        component.get("disabledDomains")
            .and_then(Value::as_array)
            .is_some_and(|domains| domains.iter().any(|domain| domain.as_str() == Some("Server")))
    }

}

impl PrefabObstacle {

    /// From its collision's frame to the prefab's.
    pub fn transform(&self) -> Affine3A {
        self.transform
    }

    /// Its collision, a `.havok` resource.
    pub fn collision_path(&self) -> &str {
        &self.collision_path
    }

}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
