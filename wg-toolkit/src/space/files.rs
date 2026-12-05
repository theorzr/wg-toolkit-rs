//! A space's files as its parts load from them, see [`SpaceFiles`]: its compiled space
//! opened once, the sections several of its parts read decoded once, and its speed
//! trees' models read once, for their trunks and their foliage.

use std::collections::HashMap;
use std::sync::Arc;
use std::io;

use tracing::warn;

use crate::res::fs::{ResFilesystem, ResReadFile};
use crate::speedtree::SpeedTree;

use super::bin::{SpaceBin, SpeedTreeInstance, Bwst, Sptr};


/// See the module's documentation.
pub struct SpaceFiles<'a> {
    /// The game's resources, which the space's models are read from.
    pub fs: &'a ResFilesystem,
    /// The space's directory, `spaces/02_malinovka` say.
    pub dir: &'a str,
    /// Its compiled space, its `space.bin`.
    pub bin: SpaceBin<ResReadFile>,
    /// The compiled space's strings, which its sections refer to by their hashes.
    pub strings: Bwst,
    /// Its speed trees, trees and bushes, in [`Sptr`]'s order: none if the section fails
    /// to read, which is logged.
    pub trees: Vec<SpeedTreeInstance>,
    /// The models of its speed trees' kinds read so far, by their `.srt` paths' hashes:
    /// none for one that failed to read.
    models: HashMap<u32, Option<Arc<SpeedTree>>>,
}

impl<'a> SpaceFiles<'a> {

    /// Open the files of a space, `spaces/02_malinovka` say.
    pub fn open(fs: &'a ResFilesystem, dir: &'a str) -> io::Result<Self> {

        let mut bin = SpaceBin::load(fs, dir)?;
        let strings = bin.read_section::<Bwst>()
            .map_err(|e| io::Error::new(e.kind(), format!("{dir}/space.bin: {e}")))?;
        let trees = bin.read_section::<Sptr>()
            .inspect_err(|e| warn!(space = dir, "Failed to read the speed trees: {e}"))
            .map(|section| section.trees)
            .unwrap_or_default();

        Ok(Self {
            fs,
            dir,
            bin,
            strings,
            trees,
            models: HashMap::new(),
        })

    }

    /// The model of a kind of speed tree, by its `.srt` path's hash, read the first time
    /// it is asked for. None for a path the strings don't hold or a file that fails to
    /// read, which is logged once.
    pub fn speed_tree(&mut self, srt_fnv: u32) -> Option<Arc<SpeedTree>> {
        let Self { fs, dir, strings, models, .. } = self;
        models.entry(srt_fnv)
            .or_insert_with(|| {
                let path = strings.get_string(srt_fnv)?;
                SpeedTree::load(fs, path)
                    .inspect_err(|e| warn!(space = *dir, path, "Failed to read a speed tree: {e}"))
                    .ok()
                    .map(Arc::new)
            })
            .clone()
    }

}
