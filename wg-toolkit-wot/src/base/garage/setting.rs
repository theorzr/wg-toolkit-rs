//! The settings the client keeps on the server, so that the player has them from any
//! computer: its `intUserSettings`, integers by integer key, which only the client knows
//! the meaning of.

use std::collections::BTreeMap;
use std::io;

use serde::{Deserialize, Serialize};

use wgtk::pickle::Value;

use crate::game::account_command::{CMD_ADD_INT_USER_SETTINGS, CMD_DEL_INT_USER_SETTINGS};
use crate::base::invalid_data;


/// How many settings a player may have. Our choice, far above the few hundred keys of the
/// client's `INT_USER_SETTINGS_KEYS`.
const SETTINGS_MAX: usize = 4096;


/// The settings of a client's player.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSettings {
    /// Their values, by key.
    values: BTreeMap<i32, i32>,
}

/// Settings changed by a client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSettingChanges {
    /// Each setting's key and new value, none if deleted, in the client's order.
    changes: Vec<(i32, Option<i32>)>,
}

impl ClientSettings {

    /// The settings of these values, by key.
    pub fn new(values: BTreeMap<i32, i32>) -> Self {
        Self { values }
    }

    /// Make these changes. It fails if they make too many settings, changing none.
    pub fn change(&mut self, changes: &ClientSettingChanges) -> io::Result<()> {

        let mut values = self.values.clone();
        for (key, value) in changes.iter() {
            match value {
                Some(value) => values.insert(key, value),
                None => values.remove(&key),
            };
        }

        if values.len() > SETTINGS_MAX {
            return Err(invalid_data(&format!("Expected at most {SETTINGS_MAX} settings, got {}", values.len())));
        }

        self.values = values;
        Ok(())

    }

    /// The settings as the account's data has them.
    pub fn to_value(&self) -> Value {
        Value::Dict(self.values.iter()
            .map(|(&key, &value)| (Value::from(key), Value::from(value)))
            .collect())
    }

}

impl ClientSettingChanges {

    /// The changes this command of the client asks for, none if it isn't about settings:
    /// `[key, value, ...]` of those to set, or `[key, ...]` of those to delete.
    pub fn of_command(command: i16, args: &[i32]) -> Option<Self> {
        let changes = match command {
            CMD_ADD_INT_USER_SETTINGS => args.chunks_exact(2).map(|pair| (pair[0], Some(pair[1]))).collect(),
            CMD_DEL_INT_USER_SETTINGS => args.iter().map(|&key| (key, None)).collect(),
            _ => return None,
        };
        Some(Self { changes })
    }

    /// Each setting's key and new value, none if deleted, the last one of a key counting.
    pub fn iter(&self) -> impl Iterator<Item = (i32, Option<i32>)> + '_ {
        self.changes.iter().copied()
    }

    /// The changes as an update of the account's data has them.
    pub fn to_value(&self) -> Value {
        Value::Dict(self.iter()
            .map(|(key, value)| (Value::from(key), value.map_or(Value::None, Value::from)))
            .collect())
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// Settings are set and deleted as the client's commands ask, and read back from a
    /// hand-over's JSON.
    #[test]
    fn changed_settings() {

        let mut settings = ClientSettings::default();
        settings.change(&ClientSettingChanges::of_command(CMD_ADD_INT_USER_SETTINGS, &[0, 5, 59, -7]).unwrap()).unwrap();
        settings.change(&ClientSettingChanges::of_command(CMD_DEL_INT_USER_SETTINGS, &[0, 3]).unwrap()).unwrap();
        assert_eq!(settings, ClientSettings::new(BTreeMap::from([(59, -7)])));
        assert_eq!(ClientSettingChanges::of_command(0, &[1]), None);

        let json = serde_json::to_vec(&settings).unwrap();
        assert_eq!(serde_json::from_slice::<ClientSettings>(&json).unwrap(), settings);

    }

    /// Too many settings are refused, those there kept.
    #[test]
    fn too_many_settings() {

        let mut settings = ClientSettings::new(BTreeMap::from([(-1, 1)]));
        let args = (0..SETTINGS_MAX as i32).flat_map(|key| [key, 0]).collect::<Vec<_>>();
        let changes = ClientSettingChanges::of_command(CMD_ADD_INT_USER_SETTINGS, &args).unwrap();

        assert!(settings.change(&changes).is_err());
        assert_eq!(settings, ClientSettings::new(BTreeMap::from([(-1, 1)])));

    }

}
