//! Pages, with a back and forward history like a browser.

use super::{MainPage, RewarpUiState, SettingsTab};

/// Never empty; `at` is the place we are at.
pub(super) struct History {
    pages: Vec<MainPage>,
    at: usize,
}

impl History {
    pub(super) fn new(first: MainPage) -> Self {
        Self {
            pages: vec![first],
            at: 0,
        }
    }

    fn visit(&mut self, page: MainPage) {
        self.pages.truncate(self.at + 1);
        // Other files may change the page without the history. Coming back to
        // the page the history is at must not make a "back" that goes nowhere.
        if self.pages[self.at] != page {
            self.pages.push(page);
            self.at += 1;
        }
    }

    fn step_back(&mut self) -> Option<MainPage> {
        self.at = self.at.checked_sub(1)?;
        Some(self.pages[self.at])
    }

    fn step_forward(&mut self) -> Option<MainPage> {
        let page = *self.pages.get(self.at + 1)?;
        self.at += 1;
        Some(page)
    }
}

impl RewarpUiState {
    pub fn navigate(&mut self, tab: MainPage) {
        if self.browsing.page != tab {
            self.history.visit(tab);
            self.enter(tab);
        }
    }

    /// The hotkey field that waited for keys is gone with its page; the next
    /// key typed anywhere would become the hotkey. Clips that were marked there
    /// cannot be seen any more.
    fn enter(&mut self, page: MainPage) {
        self.browsing.page = page;
        self.marked.clear();
        self.settings.rebind = None;
    }

    pub fn can_go_back(&self) -> bool {
        self.history.at > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.history.at + 1 < self.history.pages.len()
    }

    pub fn go_back(&mut self) {
        if let Some(page) = self.history.step_back() {
            self.enter(page);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(page) = self.history.step_forward() {
            self.enter(page);
        }
    }

    pub fn open_settings(&mut self, page: SettingsTab, tab: usize) {
        self.settings.category = page;
        self.settings.tab = tab;
        self.settings.search.clear();
        self.navigate(MainPage::Settings);
    }
}
