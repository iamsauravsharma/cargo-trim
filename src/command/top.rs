use anyhow::Result;
use clap::Parser;

use super::context::Context;
use super::query::Parts;
use super::target::top_target;
use super::utils::{show_top_number_crates, source_name_max_width};

/// Show largest crates and target folders
///
/// Without any part option every part is shown, otherwise only the given parts
#[derive(Debug, Parser)]
pub(crate) struct Top {
    /// Number of largest items to show for each part
    #[arg(default_value_t = 10)]
    number: usize,
    #[command(flatten)]
    parts: Parts,
}

impl Top {
    pub(super) fn run(&self, context: &Context) -> Result<()> {
        // location column fits every source name, read only when a crate
        // table is printed
        let width = || context.sources().map(source_name_max_width);
        if self.parts.bin() {
            let bin = context.installed_bin()?;
            show_top_number_crates(bin, "bin", width()?, self.number);
        }
        if self.parts.registry() {
            let registry = context.installed_registry()?;
            show_top_number_crates(registry, "registry", width()?, self.number);
        }
        if self.parts.git() {
            let git = context.installed_git()?;
            show_top_number_crates(git, "git", width()?, self.number);
        }
        if self.parts.target() {
            top_target(context.config_file(), self.number)?;
        }
        Ok(())
    }
}
