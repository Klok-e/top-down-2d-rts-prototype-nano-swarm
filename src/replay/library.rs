//! The saved replays a viewer can choose from, newest first, a page at a time.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

use super::{Controller, ReplayFile, clock, local_time};
use crate::{ai_battle::AiBattleLayout, scenario_selection::Scenario};

/// Rows of a page.
pub const REPLAYS_A_PAGE: usize = 10;

pub const EXTENSION: &str = ".nsreplay.json";

/// The replay files of some directories. Only the files of the page in view
/// are read.
#[derive(Debug, Default)]
pub struct ReplayLibrary {
    /// Newest first.
    files: Vec<(SystemTime, PathBuf)>,
    first: usize,
    rows: Vec<ReplayRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayRow {
    pub path: PathBuf,
    /// The local date and time the file was written.
    pub written: String,
    /// What the file holds, or why it cannot be played.
    pub summary: Result<ReplaySummary, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaySummary {
    pub scenario: String,
    pub length: String,
    pub players: String,
    pub outcome: String,
    /// What sets the build that recorded it apart from this one, if anything.
    pub build: Option<&'static str>,
}

impl ReplayLibrary {
    pub fn open<'a>(directories: impl IntoIterator<Item = &'a Path>) -> Self {
        // One directory may be given by two paths.
        let directories = directories
            .into_iter()
            .filter_map(|directory| directory.canonicalize().ok())
            .collect::<BTreeSet<_>>();
        let mut files = directories
            .into_iter()
            .filter_map(|directory| fs::read_dir(directory).ok())
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(EXTENSION))
            .map(|entry| {
                let written = entry
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                (written, entry.path())
            })
            .collect::<Vec<_>>();
        files.sort_by(|a, b| b.cmp(a));
        let mut library = Self {
            files,
            ..Self::default()
        };
        library.read_page();
        library
    }

    /// The page in view.
    pub fn rows(&self) -> &[ReplayRow] {
        &self.rows
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Files before the page in view.
    pub fn newer(&self) -> usize {
        self.first
    }

    /// Files after the page in view.
    pub fn older(&self) -> usize {
        self.len() - self.first - self.rows.len()
    }

    pub fn show_newer(&mut self) {
        self.first = self.first.saturating_sub(REPLAYS_A_PAGE);
        self.read_page();
    }

    pub fn show_older(&mut self) {
        if self.older() > 0 {
            self.first += REPLAYS_A_PAGE;
            self.read_page();
        }
    }

    fn read_page(&mut self) {
        self.rows = self.files[self.first..]
            .iter()
            .take(REPLAYS_A_PAGE)
            .map(|(written, path)| ReplayRow {
                path: path.clone(),
                written: minute_text(*written),
                summary: fs::read_to_string(path)
                    .map_err(|error| error.to_string())
                    .and_then(|text| ReplayFile::parse(&text))
                    .map(|file| ReplaySummary::of(&file)),
            })
            .collect();
    }
}

impl ReplayRow {
    /// The file's name without its extension.
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        name.strip_suffix(EXTENSION).unwrap_or(&name).to_string()
    }
}

impl ReplaySummary {
    fn of(file: &ReplayFile) -> Self {
        let scenario = file.scenario.label();
        let players = file
            .controllers
            .iter()
            .map(|seat| match seat.controller {
                Controller::Player => "Player".to_string(),
                Controller::Plan(plan) => format!("{plan:?} plan"),
                Controller::Outside => "Outside driver".to_string(),
            })
            .collect::<Vec<_>>();
        Self {
            scenario: match (file.scenario, file.layout) {
                (Scenario::AiBattle, AiBattleLayout::Flanks) => format!("{scenario}, Flanks"),
                _ => scenario.to_string(),
            },
            length: clock(file.end_tick),
            players: players.join(" vs "),
            outcome: file
                .outcome
                .as_deref()
                .map_or("unfinished".to_string(), |outcome| {
                    outcome.replace('_', " ")
                }),
            build: if file.from_another_revision() {
                Some("another build")
            } else if file.dirty_worktree {
                Some("modified build")
            } else {
                None
            },
        }
    }
}

/// `at` as a local date, hour and minute.
fn minute_text(at: SystemTime) -> String {
    let at = local_time(at);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        at.tm_year + 1900,
        at.tm_mon + 1,
        at.tm_mday,
        at.tm_hour,
        at.tm_min
    )
}
