//! A space's files as its parts load from them, see [`SpaceFiles`]: its compiled space
//! opened once, and the sections several of its parts read decoded once.

use std::io;

use tracing::warn;

use crate::res::fs::{ResFilesystem, ResReadFile};

use super::bin::{SpaceBin, SpeedTreeInstance, BWST, SPTR};


/// See the module's documentation.
pub struct SpaceFiles<'a> {
    /// The game's resources, which the space's models are read from.
    pub fs: &'a ResFilesystem,
    /// The space's directory, `spaces/02_malinovka` say.
    pub dir: &'a str,
    /// Its compiled space, its `space.bin`.
    pub bin: SpaceBin<ResReadFile>,
    /// The compiled space's strings, which its sections refer to by their hashes.
    pub strings: BWST,
    /// Its speed trees, trees and bushes, in [`SPTR`]'s order: none if the section fails
    /// to read, which is logged.
    pub trees: Vec<SpeedTreeInstance>,
}

impl<'a> SpaceFiles<'a> {

    /// Open the files of a space, `spaces/02_malinovka` say.
    pub fn open(fs: &'a ResFilesystem, dir: &'a str) -> io::Result<Self> {

        let mut bin = SpaceBin::load(fs, dir)?;
        let strings = bin.read_section::<BWST>()
            .map_err(|e| io::Error::new(e.kind(), format!("{dir}/space.bin: {e}")))?;
        let trees = bin.read_section::<SPTR>()
            .inspect_err(|e| warn!(space = dir, "Failed to read the speed trees: {e}"))
            .map(|section| section.trees)
            .unwrap_or_default();

        Ok(Self {
            fs,
            dir,
            bin,
            strings,
            trees,
        })

    }

}
