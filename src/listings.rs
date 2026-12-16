//! The directories listed this session, kept so that a pane opening one again shows it
//! at once while it is listed anew.

use std::collections::{HashMap, VecDeque};

use crate::event::Entry;
use crate::location::Location;

/// How many directories are kept; the one listed longest ago goes first.
const KEPT: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub at: jiff::ZonedDateTime,
}

#[derive(Debug, Default)]
pub struct Listings {
    by_dir: HashMap<Location, Listing>,
    /// Listed longest ago first.
    order: VecDeque<Location>,
}

impl Listings {
    pub fn get(&self, dir: &Location) -> Option<&Listing> {
        self.by_dir.get(dir)
    }

    /// Keeps `dir`'s listing, made at `at`, in place of any before.
    pub fn keep(&mut self, dir: Location, entries: Vec<Entry>, at: jiff::ZonedDateTime) {
        self.order.retain(|d| *d != dir);
        self.order.push_back(dir.clone());
        self.by_dir.insert(dir, Listing { entries, at });
        while self.order.len() > KEPT {
            if let Some(old) = self.order.pop_front() {
                self.by_dir.remove(&old);
            }
        }
    }

    /// Drops `dir`'s listing: the directory changed, or is gone.
    pub fn forget(&mut self, dir: &Location) {
        self.order.retain(|d| d != dir);
        self.by_dir.remove(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> Entry {
        Entry::file(name, 1)
    }

    #[test]
    fn the_listing_made_longest_ago_goes_first() {
        let mut l = Listings::default();
        let at = jiff::ZonedDateTime::now();
        for i in 0..=KEPT {
            l.keep(Location::new("/", format!("d{i}")), vec![entry("f")], at.clone());
        }
        assert!(l.get(&Location::new("/", "d0")).is_none());
        assert!(l.get(&Location::new("/", "d1")).is_some());
        // Listed again, d1 is the newest and stays when another comes.
        l.keep(Location::new("/", "d1"), vec![entry("g")], at.clone());
        l.keep(Location::new("/", "new"), vec![], at);
        assert_eq!(l.get(&Location::new("/", "d1")).unwrap().entries, vec![entry("g")]);
        assert!(l.get(&Location::new("/", "d2")).is_none());
    }

    #[test]
    fn a_forgotten_directory_is_not_shown_again() {
        let mut l = Listings::default();
        let dir = Location::new("nas:", "backup");
        l.keep(dir.clone(), vec![entry("a")], jiff::ZonedDateTime::now());
        l.forget(&dir);
        assert!(l.get(&dir).is_none());
    }
}
