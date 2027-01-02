//! Back and forward (Alt+← →) inside a JSON file: through the tables and the tree gone to, each as
//! it was left: its cursor, filter, sorting, widths, what is open, and what it was opened from.

use super::{sheet, tree, App, Mode};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::sync::Arc;

/// No more than this many are kept.
const MOST: usize = 100;

pub enum Place {
    Table(Box<sheet::Sheet>),
    Tree(Box<tree::Tree>),
}

#[derive(Default)]
pub struct Places {
    past: Vec<Place>,
    future: Vec<Place>,
}

impl Places {
    /// (back, forward): there is something.
    pub fn there(&self) -> (bool, bool) {
        (!self.past.is_empty(), !self.future.is_empty())
    }

    pub(super) fn clear(&mut self) {
        *self = Places::default();
    }
}

impl App {
    /// About to go elsewhere in the file: this is where back leads.
    pub(super) fn mark_place(&mut self) {
        let here = match &self.mode {
            Mode::Table(s) => Place::Table(s.clone()),
            Mode::Tree(t) => Place::Tree(t.clone()),
            _ => return,
        };
        self.places.future.clear();
        self.places.past.push(here);
        if self.places.past.len() > MOST {
            self.places.past.remove(0);
        }
    }

    /// Alt+← →, where the key is one. (Alt+h l with the vim keys; the terminal of macOS sends b f.)
    pub(super) fn on_place_key(&mut self, k: KeyEvent) -> bool {
        if k.modifiers != KeyModifiers::ALT || self.editing_cell() {
            return false;
        }
        let vim = self.cfg.vim_keys();
        let back = match k.code {
            KeyCode::Left => true,
            KeyCode::Right => false,
            KeyCode::Char(c @ ('h' | 'l')) if vim => c == 'h',
            KeyCode::Char(c @ ('b' | 'f')) if self.mac_keys => c == 'b',
            _ => return false,
        };
        self.go_place(back);
        true
    }

    fn go_place(&mut self, back: bool) {
        let from = if back { &mut self.places.past } else { &mut self.places.future };
        let Some(to) = from.pop() else {
            return self.info(if back { "Nothing before this: esc leads out" } else { "Nothing after this" });
        };
        // (the file as it is now: a cell may have been edited since)
        let (preview, here) = match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Table(s) => (s.preview.clone(), Place::Table(s)),
            Mode::Tree(t) => (t.preview.clone(), Place::Tree(t)),
            m => return self.mode = m,
        };
        if back { self.places.future.push(here) } else { self.places.past.push(here) }
        let working = match to {
            Place::Table(mut s) => {
                if let Some(json) = preview.json.as_ref().filter(|j| !s.preview.json.as_ref().is_some_and(|o| Arc::ptr_eq(o, j))) {
                    s.renew(json, preview.modified);
                }
                s.arrive();
                let working = s.working;
                self.mode = Mode::Table(s);
                working
            }
            Place::Tree(mut t) => {
                if let Some(json) = preview.json.as_ref().filter(|j| !t.preview.json.as_ref().is_some_and(|o| Arc::ptr_eq(o, j))) {
                    t.renew(json, preview.modified);
                }
                t.arrive();
                let working = t.working;
                self.mode = Mode::Tree(t);
                working
            }
        };
        self.below = None;
        // (left before its worker was done)
        if working {
            match self.mode {
                Mode::Table(_) => self.sheet_rows(true),
                _ => self.filter_tree(),
            }
        }
    }
}
