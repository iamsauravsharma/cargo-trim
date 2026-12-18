use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;

use super::context::Context;
use super::utils::{
    NO_DIRECTORY_WARNING, crate_list_type, crate_name_max_width, source_name_max_width,
};
use crate::color::Paint as _;
use crate::installed::CrateMetaData;
use crate::list_crate::Selection;

/// List crates and projects
#[derive(Debug, Parser)]
#[command(arg_required_else_help = true)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent command line flag"
)]
pub(crate) struct List {
    /// List all installed crates
    #[arg(long, short)]
    all: bool,
    /// List crates kept by filter
    ///
    /// Crates which no clean command removes because of an entry starting with
    /// `!` or because they match no plain entry of filter
    #[arg(long, short)]
    kept: bool,
    /// List old crates
    ///
    /// Older versions of registry crates which also have a newer version, and
    /// git checkouts of revisions which are not the latest fetched one
    #[arg(long, short)]
    old: bool,
    /// List crates which are both old and orphan
    #[arg(long, short = 'O')]
    old_orphan: bool,
    /// List orphan crates
    ///
    /// Crates not used by any Cargo.lock file in project directories. Without
    /// any project directory every crate is orphan
    #[arg(long, short = 'x')]
    orphan: bool,
    /// List detected projects
    ///
    /// List directories holding a scanned Cargo.lock file
    #[arg(long, short)]
    project: bool,
}

impl List {
    pub(super) fn run(&self, context: &Context) -> Result<()> {
        // location column fits every source name, read only when a crate
        // table is printed
        let width = || context.sources().map(source_name_max_width);
        if self.all {
            let bin = context.installed_bin()?;
            crate_list_type(bin, width()?, crate_name_max_width(bin), "INSTALLED BIN");
            // every installed crate is listed so no state is needed
            print_crates(
                context.installed_registry()?,
                context.installed_git()?,
                "INSTALLED ",
                width()?,
            );
        }
        if self.old {
            list_selection(context, Selection::Old, "OLD ", width()?)?;
        }
        if self.old_orphan {
            list_selection(context, Selection::OldOrphan, "OLD+ORPHAN ", width()?)?;
            // print warning if no directory present in config file
            if context.directory_is_empty() {
                println!("{}", NO_DIRECTORY_WARNING.yellow());
            }
        }
        if self.orphan {
            list_selection(context, Selection::Orphan, "ORPHAN ", width()?)?;
            // print warning if directory config is empty
            if context.directory_is_empty() {
                println!("{}", NO_DIRECTORY_WARNING.yellow());
            }
        }
        if self.kept {
            list_selection(context, Selection::Kept, "KEPT ", width()?)?;
        }
        if self.project {
            list_projects(context.lock_files()?.paths());
        }
        Ok(())
    }
}

/// list registry and git crates of a selection
fn list_selection(
    context: &Context,
    selection: Selection,
    label: &str,
    first_width: usize,
) -> Result<()> {
    let crate_list = context.crate_list()?;
    print_crates(
        &crate_list.registry(selection),
        &crate_list.git(selection),
        label,
        first_width,
    );
    Ok(())
}

/// print tables of registry and git crates sharing a crate column width
fn print_crates(
    registry: &[CrateMetaData],
    git: &[CrateMetaData],
    label: &str,
    first_width: usize,
) {
    let second_width = crate_name_max_width(registry.iter().chain(git));
    crate_list_type(
        registry,
        first_width,
        second_width,
        &format!("REGISTRY {label}CRATE"),
    );
    crate_list_type(git, first_width, second_width, &format!("GIT {label}CRATE"));
}

fn list_projects(lock_files: &[PathBuf]) {
    println!(
        "{}",
        format!("Total detected projects: {}", lock_files.len()).blue()
    );
    for (index, lock_file) in lock_files.iter().enumerate() {
        // A project is the directory that contains the detected Cargo.lock.
        let project_dir = lock_file.parent().unwrap_or(lock_file);
        println!(
            "{}: {}",
            format!("Project [{index}]").blue(),
            project_dir.display()
        );
    }
}
