use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs::{self, FileType};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use wildmatch::WildMatch;

use crate::cargo_config;
use crate::color::Paint as _;
use crate::filter::CrateFilter;
use crate::lock_file::CargoLockFiles;
use crate::output::{info, is_dry_run, outcome, verbose};
use crate::utils::modified_since;

/// Stores config file information
#[derive(Serialize, Deserialize, Default)]
pub(crate) struct ConfigFile {
    #[serde(default)]
    directory: Vec<String>,
    #[serde(default)]
    ignore: Vec<IgnoreEntry>,
    /// package spec of crates to clean, an entry starting with `!` is a crate
    /// which is never cleaned instead
    #[serde(default)]
    filter: CrateFilter,
    #[serde(default)]
    scan_hidden_folder: bool,
    #[serde(default)]
    scan_target_folder: bool,
    #[serde(default)]
    stale_days: u32,
    #[serde(skip)]
    location: PathBuf,
    #[serde(skip)]
    target_dir_cache: RefCell<cargo_config::TargetDirCache>,
}

impl ConfigFile {
    /// Perform initial config file actions
    pub(crate) fn init(config_file: &Path) -> Result<Self> {
        let mut buffer = String::new();
        let mut file = fs::File::open(config_file).context("failed to open config file")?;
        file.read_to_string(&mut buffer)
            .context("failed to read config file")?;
        if buffer.is_empty() {
            let initial_config = Self::default();
            let serialize = toml::to_string_pretty(&initial_config)
                .context("failed to convert Config to string")?;
            buffer.push_str(&serialize);
        }
        let mut deserialize_config: Self =
            toml::from_str(&buffer).context("failed to convert string to Config")?;
        deserialize_config.location = config_file.to_path_buf();
        Ok(deserialize_config)
    }

    /// return vector of directory value in config file
    pub(crate) fn directory(&self) -> &Vec<String> {
        &self.directory
    }

    /// filter deciding which crates can be cleaned
    pub(crate) fn filter(&self) -> &CrateFilter {
        &self.filter
    }

    /// scan hidden folder
    pub(crate) fn scan_hidden_folder(&self) -> bool {
        self.scan_hidden_folder
    }

    /// scan target folder
    pub(crate) fn scan_target_folder(&self) -> bool {
        self.scan_target_folder
    }

    /// point in time before which a project without activity counts as stale,
    /// `None` when stale days is 0 and no project is ever stale
    pub(crate) fn stale_cutoff(&self) -> Option<SystemTime> {
        if self.stale_days == 0 {
            return None;
        }
        SystemTime::now().checked_sub(Duration::from_secs(
            u64::from(self.stale_days) * 24 * 60 * 60,
        ))
    }

    /// Set stale days to value, 0 turns staleness off
    pub(crate) fn set_stale_days(&mut self, value: u32, save: bool) -> Result<()> {
        self.apply(save, &format!("Set stale_days to {value}"), |config| {
            config.stale_days = value;
            Ok(())
        })
    }

    /// Set scan hidden folder to value
    pub(crate) fn set_scan_hidden_folder(&mut self, value: bool, save: bool) -> Result<()> {
        self.apply(
            save,
            &format!("Set scan_hidden_folder to {value}"),
            |config| {
                config.scan_hidden_folder = value;
                Ok(())
            },
        )
    }

    /// Set scan target folder to value
    pub(crate) fn set_scan_target_folder(&mut self, value: bool, save: bool) -> Result<()> {
        self.apply(
            save,
            &format!("Set scan_target_folder to {value}"),
            |config| {
                config.scan_target_folder = value;
                Ok(())
            },
        )
    }

    /// add directory
    pub(crate) fn add_directory(&mut self, path: &str, save: bool) -> Result<()> {
        let path = absolute_directory(path)?;
        let message = format!("{} {path:?}", "Added".red());
        self.apply(save, &message, |config| {
            config.directory.push(path);
            Ok(())
        })
    }

    /// add ignore entry which is a relative or absolute path
    pub(crate) fn add_ignore(&mut self, ignore: &str, save: bool) -> Result<()> {
        self.apply(save, &format!("{} {ignore:?}", "Added".red()), |config| {
            config.ignore.push(IgnoreEntry::from(ignore.to_string()));
            Ok(())
        })
    }

    /// remove directory
    pub(crate) fn remove_directory(&mut self, path: &str, save: bool) -> Result<()> {
        let path = absolute_directory(path)?;
        let message = format!("{} {path:?}", "Removed".red());
        self.apply(save, &message, |config| {
            config.directory.retain(|data| *data != path);
            Ok(())
        })
    }

    /// remove ignore entry
    pub(crate) fn remove_ignore(&mut self, ignore: &str, save: bool) -> Result<()> {
        self.apply(save, &format!("{} {ignore:?}", "Removed".red()), |config| {
            config
                .ignore
                .retain(|entry| entry.path != Path::new(ignore));
            Ok(())
        })
    }

    /// add package spec of crate to clean, or of crate never cleaned when it
    /// starts with `!`
    pub(crate) fn add_filter(&mut self, entry: &str, save: bool) -> Result<()> {
        // validate even when the value is not applied so an invalid spec is
        // reported under dry run too
        CrateFilter::default().add(entry)?;
        self.apply(
            save,
            &format!("{} filter {entry:?}", "Added".red()),
            |config| config.filter.add(entry),
        )
    }

    /// remove filter entry
    pub(crate) fn remove_filter(&mut self, entry: &str, save: bool) -> Result<()> {
        self.apply(
            save,
            &format!("{} filter {entry:?}", "Removed".red()),
            |config| {
                config.filter.remove(entry);
                Ok(())
            },
        )
    }

    /// apply change to config and print message about it. A change for this
    /// run only still applies under dry run so the preview reflects the
    /// requested value instead of the stored one, and its message is a progress
    /// line hidden by quiet output. A change to save is neither applied nor
    /// saved under dry run and its message is a result line
    fn apply(
        &mut self,
        save: bool,
        message: &str,
        change: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if save {
            if !is_dry_run() {
                change(self)?;
                self.save()?;
            }
            outcome!("{message}");
        } else {
            change(self)?;
            info!("{message}");
        }
        Ok(())
    }

    /// List Cargo.lock file present directories by recursively analyze all
    /// folder present in directory
    pub(crate) fn list_cargo_locks(&self, path: &Path) -> Result<CargoLockFiles> {
        let mut cargo_lock_files = CargoLockFiles::new();
        // Use symlink_metadata so we don't follow symlinks when checking
        // existence/type
        if let Ok(sym_meta) = path.symlink_metadata() {
            self.collect_cargo_locks(path, sym_meta.file_type(), &mut cargo_lock_files)?;
        }
        Ok(cargo_lock_files)
    }

    /// add Cargo.lock files found at or below `path`. The type of every entry
    /// comes from its directory listing, which on most platforms needs no extra
    /// file system call, so a scan over large trees stays fast
    fn collect_cargo_locks(
        &self,
        path: &Path,
        file_type: FileType,
        cargo_lock_files: &mut CargoLockFiles,
    ) -> Result<()> {
        let is_lock_file =
            file_type.is_file() && path.file_name() == Some(OsStr::new("Cargo.lock"));
        // only folders and Cargo.lock files matter, any other file needs no
        // further check
        if file_type.is_symlink() || !(file_type.is_dir() || is_lock_file) {
            return Ok(());
        }
        if self.need_to_be_ignored(path) {
            if self.matches_ignore_entry(path) {
                verbose!("Skipping ignored path {}", path.display());
            }
        } else if file_type.is_dir() {
            let listing = DirListing::read(path)
                .context("failed to read directory while trying to find cargo.toml")?;
            if listing.has_ignore_marker {
                verbose!("Skipping {} holding {IGNORE_MARKER}", path.display());
                return Ok(());
            }
            let skip_target = (!self.scan_target_folder() && listing.has_manifest)
                .then(|| self.resolved_target_dir(path))
                .filter(|target| is_cargo_target_dir(target));
            for (entry_path, entry_type) in listing.entries {
                if skip_target.as_ref() == Some(&entry_path) {
                    continue;
                }
                self.collect_cargo_locks(&entry_path, entry_type, cargo_lock_files)?;
            }
        } else {
            // a project is stale when nothing inside it changed since the
            // cutoff
            let stale_project = self.stale_cutoff().is_some_and(|cutoff| {
                path.parent()
                    .is_some_and(|dir| !modified_since(dir, cutoff))
            });
            if stale_project {
                verbose!("Skipping Cargo.lock of stale project {}", path.display());
            } else {
                verbose!("Found {}", path.display());
                cargo_lock_files.add_path(path.to_path_buf());
            }
        }
        Ok(())
    }

    /// target directory cargo uses for the project
    fn resolved_target_dir(&self, project_dir: &Path) -> PathBuf {
        cargo_config::target_dir(project_dir, &mut self.target_dir_cache.borrow_mut())
    }

    /// collect the target directory of every rust project below `path`, keeping
    /// only those not built to since the cutoff when one is given
    pub(crate) fn project_target_dirs(
        &self,
        path: &Path,
        only_stale_since: Option<SystemTime>,
        target_dirs: &mut Vec<PathBuf>,
    ) -> Result<()> {
        let Ok(sym_meta) = path.symlink_metadata() else {
            return Ok(());
        };
        self.collect_target_dirs(path, sym_meta.file_type(), only_stale_since, target_dirs)
    }

    /// walk for [`Self::project_target_dirs`] with the type of `path` taken
    /// from its parent listing
    fn collect_target_dirs(
        &self,
        path: &Path,
        file_type: FileType,
        only_stale_since: Option<SystemTime>,
        target_dirs: &mut Vec<PathBuf>,
    ) -> Result<()> {
        if !file_type.is_dir() || self.need_to_be_ignored(path) {
            return Ok(());
        }
        let listing = DirListing::read(path)
            .context("failed to read directory while trying to find target folders")?;
        if listing.has_ignore_marker {
            return Ok(());
        }
        // a directory holding a manifest is a project, so ask cargo config
        // where its build output goes instead of assuming a folder
        // named target
        let mut resolved_target = None;
        if listing.has_manifest {
            let target = self.resolved_target_dir(path);
            if is_cargo_target_dir(&target) {
                if only_stale_since.is_none_or(|cutoff| !modified_since(&target, cutoff)) {
                    target_dirs.push(target.clone());
                }
                resolved_target = Some(target);
            }
        }
        for (entry_path, entry_type) in listing.entries {
            if resolved_target.as_ref() == Some(&entry_path) {
                continue;
            }
            self.collect_target_dirs(&entry_path, entry_type, only_stale_since, target_dirs)?;
        }
        Ok(())
    }

    /// match ignore entries as relative or absolute paths
    fn matches_ignore_entry(&self, path: &Path) -> bool {
        self.ignore.iter().any(|entry| entry.matches(path))
    }

    /// check if directory should be scanned for listing crates or not, a build
    /// output folder is recognised by resolution instead of by name
    fn need_to_be_ignored(&self, path: &Path) -> bool {
        if self.matches_ignore_entry(path) {
            return true;
        }
        // a path without a final component cannot match the name based rules
        // below
        let Some(file_name) = path.file_name() else {
            return false;
        };
        // a non UTF-8 name should not abort the whole scan; compare lossily
        let file_name = file_name.to_string_lossy();
        // skip hidden folder unless configured to be scanned
        (file_name.starts_with('.') || is_os_hidden(path)) && !self.scan_hidden_folder()
    }

    /// save struct in the config file
    fn save(&self) -> Result<()> {
        let serialized =
            toml::to_string_pretty(&self).context("config cannot be converted to pretty toml")?;
        fs::write(&self.location, serialized).context("failed to write a value to config file")?;
        Ok(())
    }
}

/// convert directory to an absolute path with `.` and `..` resolved and without
/// trailing separator so `cargo trim set -d .` stores the current directory
fn absolute_directory(path: &str) -> Result<String> {
    let absolute = std::path::absolute(path)
        .with_context(|| format!("failed to get absolute path of {path:?}"))?;
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
        .to_str()
        .map(ToString::to_string)
        .with_context(|| format!("directory {path:?} is not valid UTF-8"))
}

/// file or folder which excludes the folder holding it from scanning
const IGNORE_MARKER: &str = ".cargo-trim-ignore";

/// check if folder holds the ignore marker, checked only for folders so files
/// do not cost an extra lookup
/// entries of one directory with their types, plus what the walk needs to
/// know about the directory itself, read from the listing instead of asking the
/// file system for each name
struct DirListing {
    entries: Vec<(PathBuf, FileType)>,
    /// directory holds [`IGNORE_MARKER`], of any type
    has_ignore_marker: bool,
    /// directory holds a Cargo.toml file, or a link to one
    has_manifest: bool,
}

impl DirListing {
    fn read(dir: &Path) -> Result<Self> {
        let mut listing = Self {
            entries: Vec::new(),
            has_ignore_marker: false,
            has_manifest: false,
        };
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            // an entry gone since listing is skipped, as before
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let entry_path = entry.path();
            let file_name = entry.file_name();
            if file_name == IGNORE_MARKER {
                listing.has_ignore_marker = true;
            } else if file_name == "Cargo.toml" {
                listing.has_manifest = file_type.is_file()
                    || (file_type.is_symlink() && entry_path.is_file());
            }
            listing.entries.push((entry_path, file_type));
        }
        Ok(listing)
    }
}

/// ignore entry which is a relative or absolute path, stored as plain string in
/// config file while its normal components are compiled as wildcard pattern
/// once
#[derive(Clone, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
struct IgnoreEntry {
    path: PathBuf,
    /// wildcard pattern of every normal component, `None` for other components
    /// such as root which are compared as they are
    patterns: Vec<Option<WildMatch>>,
}

impl From<String> for IgnoreEntry {
    fn from(entry: String) -> Self {
        let path = PathBuf::from(entry);
        let patterns = path
            .components()
            .map(|component| {
                match component {
                    Component::Normal(part) => Some(WildMatch::new(&part.to_string_lossy())),
                    _ => None,
                }
            })
            .collect();
        Self { path, patterns }
    }
}

impl From<IgnoreEntry> for String {
    fn from(entry: IgnoreEntry) -> Self {
        // path was built from a string so it converts back without loss
        entry.path.to_string_lossy().into_owned()
    }
}

impl IgnoreEntry {
    /// check if path matches entry. A relative entry matches the trailing
    /// components of path while an absolute entry matches the whole path, and
    /// each component of entry may contain `*` and `?` wildcard
    fn matches(&self, path: &Path) -> bool {
        let entry_len = self.patterns.len();
        let path_len = path.components().count();
        if entry_len == 0
            || path_len < entry_len
            || (self.path.is_absolute() && path_len != entry_len)
        {
            return false;
        }
        path.components()
            .skip(path_len - entry_len)
            .zip(self.path.components().zip(&self.patterns))
            .all(|(path_part, (entry_part, pattern))| {
                match (path_part, pattern) {
                    (Component::Normal(name), Some(pattern)) => {
                        pattern.matches(&name.to_string_lossy())
                    }
                    _ => path_part == entry_part,
                }
            })
    }
}

/// cargo tags its build output, so a directory which merely shares the name or
/// the configured location is not mistaken for one
fn is_cargo_target_dir(path: &Path) -> bool {
    path.join("CACHEDIR.TAG").is_file() || path.join(".rustc_info.json").is_file()
}

/// check if the file system marks the path as hidden, which on windows is an
/// attribute rather than a leading dot
fn is_os_hidden(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;

        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        path.symlink_metadata()
            .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{ConfigFile, IgnoreEntry};

    fn config_with_ignore(ignore: &[&str]) -> ConfigFile {
        ConfigFile {
            ignore: ignore
                .iter()
                .map(|s| IgnoreEntry::from((*s).to_string()))
                .collect(),
            ..ConfigFile::default()
        }
    }

    #[test]
    fn ignore_relative_name_matches_anywhere_test() {
        let cfg = config_with_ignore(&["node_modules"]);
        assert!(cfg.need_to_be_ignored(Path::new("/a/b/node_modules")));
        assert!(cfg.need_to_be_ignored(Path::new("/x/node_modules")));
        // a whole component must match, not a substring
        assert!(!cfg.need_to_be_ignored(Path::new("/a/node_modules_old")));
    }

    #[test]
    fn ignore_relative_multi_component_matches_suffix_test() {
        let cfg = config_with_ignore(&["crates/demo"]);
        assert!(cfg.need_to_be_ignored(Path::new("/home/a/crates/demo")));
        assert!(cfg.need_to_be_ignored(Path::new("/home/b/crates/demo")));
        assert!(!cfg.need_to_be_ignored(Path::new("/home/a/crates/other")));
    }

    #[test]
    fn ignore_absolute_matches_only_exact_test() {
        let cfg = config_with_ignore(&["/abc/def"]);
        assert!(cfg.need_to_be_ignored(Path::new("/abc/def")));
        // an absolute entry must not match a deeper or relative path by suffix
        assert!(!cfg.need_to_be_ignored(Path::new("xyz/abc/def")));
        assert!(!cfg.need_to_be_ignored(Path::new("/xyz/abc/def")));
    }

    #[test]
    fn no_ignore_entry_matches_nothing_test() {
        let cfg = config_with_ignore(&[]);
        assert!(!cfg.need_to_be_ignored(Path::new("/a/b/keep_me")));
        // a path without a final component is not ignored
        assert!(!cfg.need_to_be_ignored(Path::new("/")));
    }

    #[test]
    fn hidden_folder_skipped_unless_scanned_test() {
        let hidden = Path::new("/proj/.git");
        let cfg = ConfigFile {
            scan_hidden_folder: false,
            ..ConfigFile::default()
        };
        assert!(cfg.need_to_be_ignored(hidden));
        let cfg = ConfigFile {
            scan_hidden_folder: true,
            ..ConfigFile::default()
        };
        assert!(!cfg.need_to_be_ignored(hidden));
    }

    #[test]
    fn ignore_entry_matches_regardless_of_scan_hidden_test() {
        // a hidden folder listed in ignore is skipped even when hidden scanning
        // is on
        let cfg = ConfigFile {
            ignore: vec![IgnoreEntry::from(".cache".to_string())],
            scan_hidden_folder: true,
            ..ConfigFile::default()
        };
        assert!(cfg.need_to_be_ignored(Path::new("/a/.cache")));
        // without the ignore entry the same folder would be scanned
        let cfg = ConfigFile {
            scan_hidden_folder: true,
            ..ConfigFile::default()
        };
        assert!(!cfg.need_to_be_ignored(Path::new("/a/.cache")));
    }

    #[test]
    fn multiple_ignore_entries_test() {
        let cfg = config_with_ignore(&["node_modules", "crates/demo"]);
        assert!(cfg.need_to_be_ignored(Path::new("/x/node_modules")));
        assert!(cfg.need_to_be_ignored(Path::new("/y/crates/demo")));
        assert!(!cfg.need_to_be_ignored(Path::new("/y/crates/other")));
    }

    #[test]
    fn absolute_directory_test() {
        let current = std::env::current_dir().unwrap();
        assert_eq!(
            super::absolute_directory(".").unwrap(),
            current.to_str().unwrap()
        );
        assert_eq!(
            super::absolute_directory("..").unwrap(),
            current.parent().unwrap().to_str().unwrap()
        );
        // build paths from the current directory so they are absolute on every
        // platform, a windows absolute path also needs a drive prefix
        let separator = std::path::MAIN_SEPARATOR;
        let unresolved = format!(
            "{}{separator}a{separator}b{separator}..{separator}c{separator}.{separator}",
            current.display()
        );
        assert_eq!(
            super::absolute_directory(&unresolved).unwrap(),
            current.join("a").join("c").to_str().unwrap()
        );
        let root = current.ancestors().last().unwrap().to_str().unwrap();
        assert_eq!(super::absolute_directory(root).unwrap(), root);
    }

    #[test]
    fn ignore_wildcard_test() {
        let cfg = config_with_ignore(&["*_old", "crates/*-demo", "/home/*/scratch"]);
        assert!(cfg.need_to_be_ignored(Path::new("/a/proj_old")));
        assert!(!cfg.need_to_be_ignored(Path::new("/a/proj_old/src")));
        assert!(cfg.need_to_be_ignored(Path::new("/x/crates/web-demo")));
        assert!(!cfg.need_to_be_ignored(Path::new("/x/other/web-demo")));
        assert!(cfg.need_to_be_ignored(Path::new("/home/a/scratch")));
        assert!(!cfg.need_to_be_ignored(Path::new("/home/a/b/scratch")));
        assert!(!cfg.need_to_be_ignored(Path::new("/srv/home/a/scratch")));
        // `?` matches exactly one character of a component
        let cfg = config_with_ignore(&["v?"]);
        assert!(cfg.need_to_be_ignored(Path::new("/x/v1")));
        assert!(!cfg.need_to_be_ignored(Path::new("/x/v10")));
    }

    #[test]
    fn ignore_marker_skips_folder_test() {
        let root = std::env::temp_dir().join(format!("cargo_trim_marker_{}", std::process::id()));
        for project in ["keep", "marker_file", "marker_folder"] {
            std::fs::create_dir_all(root.join(project)).unwrap();
            std::fs::write(root.join(project).join("Cargo.lock"), "").unwrap();
        }
        std::fs::write(root.join("marker_file").join(super::IGNORE_MARKER), "").unwrap();
        std::fs::create_dir(root.join("marker_folder").join(super::IGNORE_MARKER)).unwrap();
        let lock_files = ConfigFile::default().list_cargo_locks(&root).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(lock_files.paths(), &[root.join("keep").join("Cargo.lock")]);
    }

    #[test]
    fn filter_round_trip_test() {
        let cfg: ConfigFile = toml::from_str("filter = [\"!serde\", \"tokio@^1\"]").unwrap();
        assert_eq!(
            Vec::<String>::from(cfg.filter().clone()),
            ["!serde", "tokio@^1"]
        );
        let serialized = toml::to_string_pretty(&cfg).unwrap();
        assert!(serialized.contains("tokio@^1"));
    }

    #[test]
    fn invalid_filter_in_config_is_error_test() {
        assert!(toml::from_str::<ConfigFile>("filter = [\"!serde@>>1\"]").is_err());
    }

    #[test]
    fn ignore_round_trip_test() {
        let cfg: ConfigFile = toml::from_str("ignore = [\"node_modules\", \"*_old\"]").unwrap();
        assert!(cfg.need_to_be_ignored(Path::new("/a/proj_old")));
        let entries = cfg
            .ignore
            .iter()
            .cloned()
            .map(String::from)
            .collect::<Vec<_>>();
        assert_eq!(entries, ["node_modules", "*_old"]);
        let serialized = toml::to_string_pretty(&cfg).unwrap();
        assert!(serialized.contains("ignore = [\n    \"node_modules\",\n    \"*_old\",\n]"));
    }
}
