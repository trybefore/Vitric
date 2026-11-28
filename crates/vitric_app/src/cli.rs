//! The command-line options of the `vitric` binary.

use std::path::PathBuf;

pub const USAGE: &str = "usage: vitric [--vault <folder>] [--measure-startup]";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// Open this vault, and do not show the vault picker.
    pub vault: Option<PathBuf>,
    /// Print the time to the first usable frame and to the complete tree, then quit
    /// (spec section 8.5).
    pub measure_startup: bool,
}

impl Args {
    /// Reads the options after the program name.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
        let mut parsed = Args::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--vault" => {
                    let folder = args.next().ok_or("--vault needs a folder")?;
                    parsed.vault = Some(PathBuf::from(folder));
                }
                "--measure-startup" => parsed.measure_startup = true,
                other => return Err(format!("unknown option {other:?}")),
            }
        }
        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn no_options_gives_the_defaults() {
        assert_eq!(parse(&[]), Ok(Args::default()));
    }

    #[test]
    fn vault_and_measure_startup() {
        assert_eq!(
            parse(&["--measure-startup", "--vault", "/my vault"]),
            Ok(Args {
                vault: Some(PathBuf::from("/my vault")),
                measure_startup: true,
            })
        );
    }

    #[test]
    fn unknown_options_and_a_missing_folder_are_errors() {
        assert!(parse(&["--vault"]).is_err());
        assert!(parse(&["--fast"]).is_err());
        assert!(parse(&["notes"]).is_err());
    }
}
