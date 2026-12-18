use std::cell::{OnceCell, RefCell, RefMut};

use anyhow::Result;

use crate::config_file::ConfigFile;
use crate::dir_path::DirPath;
use crate::installed::{self, CrateMetaData, Sources};
use crate::list_crate::CrateList;
use crate::lock_file::{self, CargoLockFiles, UsedCrates};
use crate::output::verbose;
use crate::remove::RegistryDir;

/// Everything a command may work on. Only paths and config are read up front,
/// every other part is built the first time a command asks for it, so a
/// command never scans projects or measures crates it does not use
pub(super) struct Context {
    dir_path: DirPath,
    config_file: ConfigFile,
    sources: OnceCell<Sources>,
    lock_files: OnceCell<CargoLockFiles>,
    used: OnceCell<UsedCrates>,
    installed_bin: OnceCell<Vec<CrateMetaData>>,
    installed_registry: OnceCell<Vec<CrateMetaData>>,
    installed_git: OnceCell<Vec<CrateMetaData>>,
    crate_list: OnceCell<CrateList>,
    registry_dir: OnceCell<RefCell<RegistryDir>>,
}

impl Context {
    pub(super) fn new(dir_path: DirPath, config_file: ConfigFile) -> Self {
        Self {
            dir_path,
            config_file,
            sources: OnceCell::new(),
            lock_files: OnceCell::new(),
            used: OnceCell::new(),
            installed_bin: OnceCell::new(),
            installed_registry: OnceCell::new(),
            installed_git: OnceCell::new(),
            crate_list: OnceCell::new(),
            registry_dir: OnceCell::new(),
        }
    }

    pub(super) fn dir_path(&self) -> &DirPath {
        &self.dir_path
    }

    pub(super) fn config_file(&self) -> &ConfigFile {
        &self.config_file
    }

    pub(super) fn config_file_mut(&mut self) -> &mut ConfigFile {
        &mut self.config_file
    }

    pub(super) fn directory_is_empty(&self) -> bool {
        self.config_file.directory().is_empty()
    }

    /// remote url of every registry index and git db
    pub(super) fn sources(&self) -> Result<&Sources> {
        try_init(&self.sources, || {
            Sources::new(self.dir_path.index_dir(), self.dir_path.db_dir())
        })
    }

    /// Cargo.lock files of every project directory
    pub(super) fn lock_files(&self) -> Result<&CargoLockFiles> {
        try_init(&self.lock_files, || {
            let lock_files = lock_file::find_lock_files(&self.config_file)?;
            verbose!("Found {} Cargo.lock file(s)", lock_files.paths().len());
            Ok(lock_files)
        })
    }

    /// registry and git crates used by Cargo.lock files
    fn used(&self) -> Result<&UsedCrates> {
        try_init(&self.used, || {
            lock_file::used_crates(self.lock_files()?.paths(), self.sources()?)
        })
    }

    pub(super) fn installed_bin(&self) -> Result<&[CrateMetaData]> {
        try_init(&self.installed_bin, || {
            installed::installed_bin(self.dir_path.bin_dir())
        })
        .map(Vec::as_slice)
    }

    pub(super) fn installed_registry(&self) -> Result<&[CrateMetaData]> {
        try_init(&self.installed_registry, || {
            let crates =
                installed::installed_registry(self.dir_path.src_dir(), self.dir_path.cache_dir())?;
            verbose!("Found {} registry crate(s) installed", crates.len());
            Ok(crates)
        })
        .map(Vec::as_slice)
    }

    pub(super) fn installed_git(&self) -> Result<&[CrateMetaData]> {
        try_init(&self.installed_git, || {
            let crates =
                installed::installed_git(self.dir_path.checkout_dir(), self.dir_path.db_dir())?;
            verbose!("Found {} git crate(s) installed", crates.len());
            Ok(crates)
        })
        .map(Vec::as_slice)
    }

    /// installed registry and git crates with their old, orphan and kept state
    pub(super) fn crate_list(&self) -> Result<&CrateList> {
        try_init(&self.crate_list, || {
            let used = self.used()?;
            CrateList::new(
                self.installed_registry()?,
                self.installed_git()?,
                used,
                self.dir_path.db_dir(),
                self.config_file.filter(),
            )
        })
    }

    /// registry folders crates are removed from, read when first removing a
    /// registry crate so it reflects a light cleanup or wipe done before
    pub(super) fn registry_dir(&self) -> Result<RefMut<'_, RegistryDir>> {
        try_init(&self.registry_dir, || {
            Ok(RefCell::new(RegistryDir::new(
                self.dir_path.index_dir(),
                self.installed_registry()?,
            )?))
        })
        .map(RefCell::borrow_mut)
    }
}

/// value of cell, built by `init` when cell is still empty. An error leaves
/// cell empty
fn try_init<T>(cell: &OnceCell<T>, init: impl FnOnce() -> Result<T>) -> Result<&T> {
    if let Some(value) = cell.get() {
        return Ok(value);
    }
    let value = init()?;
    Ok(cell.get_or_init(|| value))
}
