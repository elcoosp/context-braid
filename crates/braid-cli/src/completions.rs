//! Shell completion generation and installation (M19 T1/A3): `braid
//! completions <shell>` prints the script on stdout, `braid install
//! --completions <shell>` installs it into the shell's user completion
//! directory. Generation always derives from the localized
//! [`build_cli`](crate::build_cli) definition, so new subcommands appear in
//! completions automatically.

use crate::cli::build_cli;
use anyhow::{Context, Result};
use clap::ValueEnum;
use clap_complete::Shell as CompleteShell;
use std::path::{Path, PathBuf};

/// The shells `braid` ships completions for (M19 T1: `completions
/// {zsh,bash,fish}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionShell {
    /// GNU Bash.
    Bash,
    /// Zsh.
    Zsh,
    /// Fish.
    Fish,
}

impl CompletionShell {
    /// The shell name as used on the command line (`--completions zsh`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
        }
    }

    /// The conventional user completion subdirectory, relative to a base
    /// directory (XDG data/config roots in the default install).
    #[must_use]
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Bash => "bash-completion/completions",
            Self::Zsh => "zsh/site-functions",
            Self::Fish => "fish/completions",
        }
    }

    /// The generated file name inside the completion directory.
    #[must_use]
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Bash => "braid.bash",
            Self::Zsh => "_braid",
            Self::Fish => "braid.fish",
        }
    }

    fn clap_shell(self) -> CompleteShell {
        match self {
            Self::Bash => CompleteShell::Bash,
            Self::Zsh => CompleteShell::Zsh,
            Self::Fish => CompleteShell::Fish,
        }
    }
}

/// Generates the completion script for `shell` (stdout surface of `braid
/// completions <shell>`).
///
/// # Errors
///
/// Returns an error when the script cannot be rendered (practically never:
/// generation is pure over the command definition).
pub fn generate(shell: CompletionShell) -> Result<String> {
    let mut command = build_cli();
    let mut buffer = Vec::new();
    clap_complete::generate(shell.clap_shell(), &mut command, "braid", &mut buffer);
    String::from_utf8(buffer).context("completion scripts are UTF-8")
}

/// Writes the completion script for `shell` into `dir` (creating it), and
/// returns the written path — the testable core of `install --completions`
/// (M19 A3).
///
/// # Errors
///
/// Returns an error when the directory cannot be created or the script
/// cannot be written.
pub fn install_into(dir: &Path, shell: CompletionShell) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("creating the completion directory {}", dir.display()))?;
    let script = generate(shell)?;
    let target = dir.join(shell.file_name());
    std::fs::write(&target, script).with_context(|| format!("writing {}", target.display()))?;
    Ok(target)
}

/// The default user completion install for `shell` (the `install
/// --completions` step): XDG data/config directories per shell.
///
/// # Errors
///
/// Returns an error when the user directories cannot be resolved or the
/// write fails.
pub fn install_default(shell: CompletionShell) -> Result<PathBuf> {
    let base = match shell {
        CompletionShell::Bash | CompletionShell::Zsh => dirs::data_dir(),
        CompletionShell::Fish => dirs::config_dir(),
    }
    .context("could not resolve the user completion directory")?;
    let dir = base.join(shell.dir_name());
    install_into(&dir, shell)
}

/// The `completions shell` CLI argument (moved beside the completion
/// machinery it feeds; `cli.rs` re-exports it for the parse tree).

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CompletionShellArg {
    /// GNU Bash.
    Bash,
    /// Zsh.
    Zsh,
    /// Fish.
    Fish,
}

impl From<CompletionShellArg> for CompletionShell {
    fn from(value: CompletionShellArg) -> Self {
        match value {
            CompletionShellArg::Bash => Self::Bash,
            CompletionShellArg::Zsh => Self::Zsh,
            CompletionShellArg::Fish => Self::Fish,
        }
    }
}
