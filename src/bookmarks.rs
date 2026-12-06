//! Bookmarks: addresses kept for each server, apart for the left and the right pane, in
//! a TOML file. The file is `bookmarks.toml` in rse's configuration directory, or the one
//! `--bookmarks` names, which then stands in for it entirely. A pane's bookmarks menu
//! lists those of the server the pane is on, for its side.
//!
//! ```toml
//! [local]
//! left = ["/home/sky/projects"]
//!
//! ["sftp://me@box"]
//! right = ["sftp://me@box/srv/www"]
//! ```
//!
//! No password is ever written: an address keeps only its login.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::event::PaneId;
use crate::location::Location;

/// One server's bookmarks: the left pane's and the right pane's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Sides {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    left: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    right: Vec<String>,
}

impl Sides {
    fn side(&self, pane: PaneId) -> &Vec<String> {
        if pane == 0 { &self.left } else { &self.right }
    }

    fn side_mut(&mut self, pane: PaneId) -> &mut Vec<String> {
        if pane == 0 { &mut self.left } else { &mut self.right }
    }
}

/// The server a location is on, as the file names its table: `local`, `nas:`, or
/// `sftp://me@box:2222` (login only, never a password).
pub fn server(loc: &Location) -> String {
    match &loc.endpoint {
        Some(ep) => format!("{}://{}", ep.scheme.name(), ep.authority()),
        None if loc.is_local() => "local".to_owned(),
        None => loc.fs.clone(),
    }
}

/// The address a bookmark keeps for a location, which Go to reads back.
pub fn address(loc: &Location) -> String {
    loc.to_string()
}

#[derive(Debug, Clone, Default)]
pub struct Bookmarks {
    /// Where they are kept; `None` keeps them in memory only.
    file: Option<PathBuf>,
    servers: BTreeMap<String, Sides>,
}

impl Bookmarks {
    /// `bookmarks.toml` beside the settings file in rse's configuration directory.
    pub fn default_path() -> Option<PathBuf> {
        Some(crate::config::Config::default_path()?.with_file_name("bookmarks.toml"))
    }

    /// Bookmarks kept in memory only (tests, or no configuration directory).
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The bookmarks of `file`; none yet when it is not there.
    ///
    /// # Errors
    /// Fails when the file cannot be read or is no bookmarks file, saying where.
    pub fn load(file: &Path) -> Result<Self> {
        let servers = read(file).with_context(|| file.display().to_string())?;
        Ok(Self { file: Some(file.to_path_buf()), servers })
    }

    /// The file they are kept in.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// The addresses bookmarked on `loc`'s server for `pane`'s side, in the order they
    /// were added.
    pub fn list(&self, loc: &Location, pane: PaneId) -> &[String] {
        self.servers.get(&server(loc)).map_or(&[], |s| s.side(pane))
    }

    /// Whether `loc` is bookmarked for `pane`'s side.
    pub fn contains(&self, loc: &Location, pane: PaneId) -> bool {
        self.list(loc, pane).contains(&address(loc))
    }

    /// Adds `loc` for `pane`'s side, or with `on` false takes it out, and writes the
    /// file. The file is read again first, so that what another rse wrote meanwhile
    /// stays.
    ///
    /// # Errors
    /// Fails, changing nothing, when the file cannot be read or written.
    pub fn set(&mut self, loc: &Location, pane: PaneId, on: bool) -> Result<()> {
        self.change(&server(loc), pane, &address(loc), on)
    }

    /// Takes `address` out of `loc`'s server's bookmarks for `pane`'s side.
    ///
    /// # Errors
    /// As [`Bookmarks::set`].
    pub fn remove(&mut self, loc: &Location, pane: PaneId, address: &str) -> Result<()> {
        self.change(&server(loc), pane, address, false)
    }

    fn change(&mut self, server: &str, pane: PaneId, address: &str, on: bool) -> Result<()> {
        let mut servers = match &self.file {
            Some(file) => read(file).with_context(|| file.display().to_string())?,
            None => self.servers.clone(),
        };
        let list = servers.entry(server.to_owned()).or_default().side_mut(pane);
        let at = list.iter().position(|a| a == address);
        match (on, at) {
            (true, None) => list.push(address.to_owned()),
            (false, Some(i)) => {
                list.remove(i);
            }
            _ => {}
        }
        servers.retain(|_, s| *s != Sides::default());
        if let Some(file) = &self.file {
            let text = toml::to_string(&servers)?;
            write(file, &text).with_context(|| file.display().to_string())?;
        }
        self.servers = servers;
        Ok(())
    }
}

fn read(file: &Path) -> Result<BTreeMap<String, Sides>> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(toml::from_str(&text)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e.into()),
    }
}

/// Writes `text` to `file` through a file beside it, so that a crash leaves the old one.
fn write(file: &Path, text: &str) -> io::Result<()> {
    let dir = file.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}", std::process::id()));
    let tmp = dir.join(name);
    fs::write(&tmp, text)?;
    fs::rename(&tmp, file).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::{Endpoint, Scheme};

    fn sftp() -> Location {
        let ep = Endpoint {
            scheme: Scheme::Sftp,
            user: Some("me".to_owned()),
            host: "box".to_owned(),
            port: None,
            pass: Some("secret-obscured".to_owned()),
        };
        Location::on(ep, "/srv/www")
    }

    #[test]
    fn servers_are_named_without_passwords() {
        assert_eq!(server(&Location::new("/", "home/sky")), "local");
        assert_eq!(server(&Location::new("nas:", "backup")), "nas:");
        assert_eq!(server(&sftp()), "sftp://me@box");
        assert!(!address(&sftp()).contains("secret"), "{}", address(&sftp()));
    }

    #[test]
    fn bookmarks_are_kept_per_server_and_side_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rse/bookmarks.toml");
        let mut b = Bookmarks::load(&file).unwrap();
        let home = Location::new("/", "home/sky/projects");
        b.set(&home, 0, true).unwrap();
        b.set(&sftp(), 1, true).unwrap();
        b.set(&sftp(), 1, true).unwrap();
        assert!(b.contains(&home, 0) && !b.contains(&home, 1));
        assert_eq!(b.list(&Location::new("/", "tmp"), 0), ["/home/sky/projects"]);
        assert_eq!(b.list(&Location::new("nas:", ""), 0), [] as [String; 0]);
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(
            text,
            "[local]\nleft = [\"/home/sky/projects\"]\n\n[\"sftp://me@box\"]\nright = [\"sftp://me@box/srv/www\"]\n"
        );
        // What another rse writes meanwhile stays.
        let mut other = Bookmarks::load(&file).unwrap();
        other.set(&Location::new("nas:", "photos"), 0, true).unwrap();
        b.set(&home, 0, false).unwrap();
        let again = Bookmarks::load(&file).unwrap();
        assert!(again.contains(&Location::new("nas:", "photos"), 0));
        assert!(!again.contains(&home, 0));
        b.remove(&sftp(), 1, "sftp://me@box/srv/www").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "[\"nas:\"]\nleft = [\"nas:photos\"]\n");
    }

    #[test]
    fn a_broken_file_is_an_error_that_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bookmarks.toml");
        fs::write(&file, "[local]\nmiddle = []\n").unwrap();
        let error = format!("{:#}", Bookmarks::load(&file).unwrap_err());
        assert!(error.contains("bookmarks.toml") && error.contains("middle"), "{error}");
    }
}
