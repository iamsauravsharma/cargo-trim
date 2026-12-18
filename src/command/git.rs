use anyhow::Result;
use clap::Parser;

use super::clean::{Cache, CrateSelection, clean_crates, light_cleanup};
use super::context::Context;
use super::utils::{count_in, print_dash};
use super::{DryRun, query_full_width, query_print};
use crate::dir_path::DirPath;
use crate::installed::CrateMetaData;
use crate::list_crate::Selection;
use crate::utils::{convert_pretty, get_size, get_size_except};
/// Operate only on git cache
#[derive(Debug, Parser)]
#[command(arg_required_else_help = true)]
pub(crate) struct Git {
    /// Clean all git crates
    #[arg(long, short)]
    all: bool,
    #[command(flatten)]
    pub(super) dry_run: DryRun,
    /// Remove git checkouts but keep git db
    #[arg(long = "light", short)]
    light_cleanup: bool,
    #[command(flatten)]
    selection: CrateSelection,
}

impl Git {
    pub(super) fn run(&self, context: &Context) -> Result<()> {
        let dir_path = context.dir_path();
        if self.light_cleanup && (self.all || self.selection.is_chosen()) {
            // state crates as they were before light cleanup removes sources
            context.crate_list()?;
        }
        if self.light_cleanup {
            light_cleanup(Cache::Git, dir_path);
        }
        self.selection.clean(Cache::Git, context)?;
        if self.all {
            clean_crates(Cache::Git, "", context, Selection::All)?;
        }
        Ok(())
    }
}

pub(super) fn query_size_git(dir_path: &DirPath, installed: &[CrateMetaData]) -> u64 {
    let (checkout_dir, db_dir) = (dir_path.checkout_dir(), dir_path.db_dir());
    // measure every part once and build total from them
    let checkout_size = get_size(checkout_dir).unwrap_or(0);
    let db_size = get_size(db_dir).unwrap_or(0);
    let git_dir_size =
        checkout_size + db_size + get_size_except(dir_path.git_dir(), &[checkout_dir, db_dir]);
    query_print(
        &format!("Total size of {} .cargo/git crates:", installed.len()),
        &convert_pretty(git_dir_size),
    );
    query_print(
        &format!(
            "   \u{251c} Size of {} .cargo/git/checkouts folder",
            count_in(installed, checkout_dir)
        ),
        &convert_pretty(checkout_size),
    );
    query_print(
        &format!(
            "   \u{2514} Size of {} .cargo/git/db folder",
            count_in(installed, db_dir)
        ),
        &convert_pretty(db_size),
    );
    print_dash(query_full_width());
    git_dir_size
}
