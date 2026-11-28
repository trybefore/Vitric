//! The OS folders for Vitric's own files. We find them without a crate (spec section 5.4).

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    /// Linux and the other systems that use the XDG folders.
    Unix,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Unix
        }
    }
}

/// The folder for `config.json`, and the folder for logs and recovery copies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDirs {
    pub config: PathBuf,
    pub data: PathBuf,
}

impl AppDirs {
    /// The folders for this OS and this process environment. `None` when the environment
    /// does not give them, for example when `HOME` is not set.
    pub fn from_env() -> Option<Self> {
        Self::resolve(Os::current(), |name| std::env::var_os(name))
    }

    /// The folders for `os`, with the environment variables that `var` gives.
    pub fn resolve(os: Os, var: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        match os {
            Os::Windows => Some(Self {
                config: set("APPDATA")?.join("Vitric"),
                data: set("LOCALAPPDATA")?.join("Vitric"),
            }),
            Os::MacOs => {
                let dir = set("HOME")?
                    .join("Library")
                    .join("Application Support")
                    .join("Vitric");
                Some(Self {
                    config: dir.clone(),
                    data: dir,
                })
            }
            Os::Unix => {
                // The XDG Base Directory spec says to ignore a relative path in these
                // variables. The check uses the Unix rule on every host, so the tests give
                // the same result on Windows, where `/cfg` is not absolute.
                let xdg = |name: &str| {
                    set(name).filter(|p| p.as_os_str().as_encoded_bytes().first() == Some(&b'/'))
                };
                let home = set("HOME");
                let config =
                    xdg("XDG_CONFIG_HOME").or_else(|| Some(home.clone()?.join(".config")))?;
                let data =
                    xdg("XDG_DATA_HOME").or_else(|| Some(home?.join(".local").join("share")))?;
                Some(Self {
                    config: config.join("vitric"),
                    data: data.join("vitric"),
                })
            }
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.json")
    }

    pub fn logs(&self) -> PathBuf {
        self.data.join("logs")
    }

    pub fn recovery(&self) -> PathBuf {
        self.data.join("recovery")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn windows_uses_appdata_and_localappdata() {
        let dirs = AppDirs::resolve(
            Os::Windows,
            env(&[
                ("APPDATA", r"C:\Users\a\AppData\Roaming"),
                ("LOCALAPPDATA", r"C:\Users\a\AppData\Local"),
            ]),
        )
        .unwrap();
        assert_eq!(
            dirs.config,
            PathBuf::from(r"C:\Users\a\AppData\Roaming").join("Vitric")
        );
        assert_eq!(
            dirs.data,
            PathBuf::from(r"C:\Users\a\AppData\Local").join("Vitric")
        );
        assert_eq!(AppDirs::resolve(Os::Windows, env(&[])), None);
    }

    #[test]
    fn unix_uses_the_xdg_folders() {
        let dirs = AppDirs::resolve(
            Os::Unix,
            env(&[
                ("HOME", "/home/a"),
                ("XDG_CONFIG_HOME", "/cfg"),
                ("XDG_DATA_HOME", "/data"),
            ]),
        )
        .unwrap();
        assert_eq!(dirs.config, PathBuf::from("/cfg/vitric"));
        assert_eq!(dirs.data, PathBuf::from("/data/vitric"));
    }

    #[test]
    fn unix_falls_back_to_home_for_missing_or_relative_xdg_folders() {
        let dirs = AppDirs::resolve(
            Os::Unix,
            env(&[
                ("HOME", "/home/a"),
                ("XDG_CONFIG_HOME", "relative/cfg"),
                ("XDG_DATA_HOME", ""),
            ]),
        )
        .unwrap();
        assert_eq!(dirs.config, PathBuf::from("/home/a/.config/vitric"));
        assert_eq!(dirs.data, PathBuf::from("/home/a/.local/share/vitric"));
        assert_eq!(AppDirs::resolve(Os::Unix, env(&[])), None);
    }

    #[test]
    fn macos_uses_application_support_for_both() {
        let dirs = AppDirs::resolve(Os::MacOs, env(&[("HOME", "/Users/a")])).unwrap();
        let expected = PathBuf::from("/Users/a/Library/Application Support/Vitric");
        assert_eq!(dirs.config, expected);
        assert_eq!(dirs.data, expected);
        assert_eq!(dirs.config_file(), expected.join("config.json"));
        assert_eq!(dirs.logs(), expected.join("logs"));
        assert_eq!(dirs.recovery(), expected.join("recovery"));
    }
}
