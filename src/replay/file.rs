//! The replay file: one JSON document, a line for each field, order, checksum
//! and tuning group.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};
use serde_json::ser::Formatter;

use super::{MatchOrder, OrderSource, library::EXTENSION};
use crate::{
    ai_battle::AiBattleLayout, brush_policy::Plan, nanobot::SwarmId, scenario_selection::Scenario,
    tuning::Tuning,
};

/// The version of the file's layout.
pub const FORMAT: u32 = 1;

/// What drives a swarm of a recorded match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Controller {
    /// The player, with agent control: its orders are in the log.
    Player,
    /// A scripted plan, which gives its orders again during playback.
    Plan(Plan),
    /// A driver outside the game: its orders are in the log.
    Outside,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat {
    pub swarm: SwarmId,
    pub controller: Controller,
}

/// An accepted order with the count of completed fixed ticks at which it was
/// given: it is in effect for the tick after.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoggedOrder {
    pub tick: u64,
    pub swarm: SwarmId,
    pub source: OrderSource,
    pub order: MatchOrder,
}

/// The total of `state.checksum` at the end of a fixed tick, before the orders
/// given there. Only a file's last one, at its `end_tick`, is taken after them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksumMark {
    pub tick: u64,
    #[serde(with = "hex")]
    pub total: u64,
}

/// Everything a match is a function of, and what it came to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayFile {
    pub format: u32,
    pub code_revision: String,
    pub dirty_worktree: bool,
    pub scenario: Scenario,
    pub layout: AiBattleLayout,
    pub seed: u64,
    pub controllers: Vec<Seat>,
    /// Completed fixed ticks at the end of the recording.
    pub end_tick: u64,
    /// How the match ended, when it did.
    pub outcome: Option<String>,
    pub orders: Vec<LoggedOrder>,
    pub checksums: Vec<ChecksumMark>,
    /// The tuning at tick 0; later changes are orders.
    pub tuning: Tuning,
}

impl ReplayFile {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        Self::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Header {
            format: u32,
        }
        let Header { format } =
            serde_json::from_str(text).map_err(|error| format!("not a replay: {error}"))?;
        if format != FORMAT {
            return Err(format!(
                "replay format {format} is not supported; this build plays format {FORMAT}"
            ));
        }
        let mut replay: Self =
            serde_json::from_str(text).map_err(|error| format!("invalid replay: {error}"))?;
        replay
            .tuning
            .validate()
            .map_err(|error| format!("invalid replay: {error}"))?;
        if replay.end_tick == 0 {
            return Err("invalid replay: it holds no fixed tick".into());
        }
        replay.orders.sort_by_key(|order| order.tick);
        Ok(replay)
    }

    /// Whether another code revision recorded the file.
    pub fn from_another_revision(&self) -> bool {
        self.code_revision != env!("NANO_SWARM_CODE_REVISION")
    }

    pub fn to_text(&self) -> String {
        let mut text = Vec::new();
        let mut serializer =
            serde_json::Serializer::with_formatter(&mut text, EntryPerLine::default());
        self.serialize(&mut serializer)
            .expect("a replay holds only plain data");
        text.push(b'\n');
        String::from_utf8(text).expect("JSON is UTF-8")
    }

    /// Write the file whole or not at all, in place of one that has the name.
    /// Returns its size in bytes.
    pub fn write(&self, path: &Path) -> io::Result<usize> {
        self.publish(path, |written| fs::rename(written, path))
    }

    /// Write the file whole or not at all as `stem` in `directory`, with a number
    /// after it when the name is taken: another game may save the same scenario in
    /// the same second. Returns its path and its size in bytes.
    pub(super) fn write_new(&self, directory: &Path, stem: &str) -> io::Result<(PathBuf, usize)> {
        let mut path = directory.join(format!("{stem}{EXTENSION}"));
        let bytes = self.publish(&path.clone(), |written| {
            for copy in 2.. {
                match fs::hard_link(written, &path) {
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        path = directory.join(format!("{stem}-{copy}{EXTENSION}"));
                    }
                    result => {
                        result?;
                        break;
                    }
                }
            }
            fs::remove_file(written)
        })?;
        Ok((path, bytes))
    }

    /// Write a temporary file beside `path` and let `name` give it its name.
    fn publish(
        &self,
        path: &Path,
        name: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<usize> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let text = self.to_text();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut temporary = path
            .file_name()
            .ok_or_else(|| io::Error::other("the path must name a file"))?
            .to_owned();
        temporary.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let temporary = path.with_file_name(temporary);
        let result = File::create(&temporary)
            .and_then(|mut file| {
                file.write_all(text.as_bytes())?;
                // A power cut must not leave the name with an empty file.
                file.sync_all()
            })
            .and_then(|()| name(&temporary));
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result.map(|()| text.len())
    }
}

/// Breaks lines only between the members of the document and of its direct
/// children.
#[derive(Default)]
struct EntryPerLine {
    depth: usize,
    has_members: bool,
}

impl EntryPerLine {
    const BROKEN_DEPTH: usize = 2;

    fn open<W: ?Sized + Write>(&mut self, writer: &mut W, bracket: &[u8]) -> io::Result<()> {
        self.depth += 1;
        self.has_members = false;
        writer.write_all(bracket)
    }

    fn close<W: ?Sized + Write>(&mut self, writer: &mut W, bracket: &[u8]) -> io::Result<()> {
        self.depth -= 1;
        if self.has_members && self.depth < Self::BROKEN_DEPTH {
            self.new_line(writer)?;
        }
        writer.write_all(bracket)
    }

    fn separate<W: ?Sized + Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        if !first {
            writer.write_all(b",")?;
        }
        if self.depth <= Self::BROKEN_DEPTH {
            self.new_line(writer)
        } else if first {
            Ok(())
        } else {
            writer.write_all(b" ")
        }
    }

    fn new_line<W: ?Sized + Write>(&self, writer: &mut W) -> io::Result<()> {
        writer.write_all(b"\n")?;
        writer.write_all(&b"    "[..2 * self.depth])
    }
}

impl Formatter for EntryPerLine {
    fn begin_array<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.open(writer, b"[")
    }

    fn end_array<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.close(writer, b"]")
    }

    fn begin_array_value<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.separate(writer, first)
    }

    fn end_array_value<W: ?Sized + Write>(&mut self, _: &mut W) -> io::Result<()> {
        self.has_members = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.open(writer, b"{")
    }

    fn end_object<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.close(writer, b"}")
    }

    fn begin_object_key<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.separate(writer, first)
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        writer.write_all(b": ")
    }

    fn end_object_value<W: ?Sized + Write>(&mut self, _: &mut W) -> io::Result<()> {
        self.has_members = true;
        Ok(())
    }
}

/// A checksum as `state.checksum` gives it: 16 hexadecimal digits.
mod hex {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{value:016x}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let digits = String::deserialize(deserializer)?;
        u64::from_str_radix(&digits, 16).map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use bevy::prelude::IVec2;

    use super::*;

    fn replay() -> ReplayFile {
        let logged = |tick, source, order| LoggedOrder {
            tick,
            swarm: SwarmId::PLAYER,
            source,
            order,
        };
        let cell = IVec2::new(-3, 18);
        let mut tuning = Tuning::default();
        tuning.held_ground.held_attack_bonus = 0.1 + 0.2;
        ReplayFile {
            format: FORMAT,
            code_revision: "abc".into(),
            dirty_worktree: true,
            scenario: Scenario::Standard,
            layout: AiBattleLayout::Standard,
            seed: u64::MAX,
            controllers: vec![
                Seat {
                    swarm: SwarmId::PLAYER,
                    controller: Controller::Player,
                },
                Seat {
                    swarm: SwarmId(1),
                    controller: Controller::Plan(Plan::Expand),
                },
            ],
            end_tick: 700,
            outcome: None,
            orders: vec![
                logged(0, OrderSource::Player, MatchOrder::Claim(cell)),
                logged(1, OrderSource::AgentControl, MatchOrder::Release(cell)),
                logged(2, OrderSource::Player, MatchOrder::DefenderTarget(40)),
                logged(
                    3,
                    OrderSource::Player,
                    MatchOrder::Stronghold { cell, share: 20 },
                ),
                logged(4, OrderSource::Player, MatchOrder::ClearStronghold(cell)),
                logged(
                    5,
                    OrderSource::Player,
                    MatchOrder::Attack {
                        from: cell,
                        target: IVec2::ONE,
                    },
                ),
                logged(6, OrderSource::Player, MatchOrder::CancelAttack(IVec2::ONE)),
                logged(
                    7,
                    OrderSource::AgentControl,
                    MatchOrder::Tuning {
                        key: "combat.base_attack".into(),
                        value: 0.1 + 0.2,
                    },
                ),
            ],
            checksums: vec![ChecksumMark {
                tick: 600,
                total: 0x00ab_cdef_0123_4567,
            }],
            tuning,
        }
    }

    #[test]
    fn a_replay_read_back_equals_the_one_written() {
        let replay = replay();
        assert_eq!(ReplayFile::parse(&replay.to_text()), Ok(replay));
    }

    #[test]
    fn the_shipped_tuning_survives_the_file_exactly() {
        let (_, tuning) = crate::tuning::TuningStore::load(crate::tuning::default_path()).unwrap();
        let replay = ReplayFile { tuning, ..replay() };
        assert_eq!(ReplayFile::parse(&replay.to_text()), Ok(replay));
    }

    #[test]
    fn a_file_whose_tuning_the_game_cannot_run_is_refused() {
        let mut broken = replay();
        broken.tuning.combat.attack_interval_ticks = 0;
        let error = ReplayFile::parse(&broken.to_text()).unwrap_err();
        assert!(error.contains("combat.attack_interval_ticks"), "{error}");
    }

    #[test]
    fn games_that_save_in_the_same_second_each_get_a_whole_file_of_their_own() {
        let directory =
            std::env::temp_dir().join(format!("nano-swarm-write-new-{}", std::process::id()));
        let replay = replay();
        let mut paths = std::thread::scope(|scope| {
            let savers = (0..8)
                .map(|_| scope.spawn(|| replay.write_new(&directory, "now-standard").unwrap().0))
                .collect::<Vec<_>>();
            savers
                .into_iter()
                .map(|saver| saver.join().unwrap())
                .collect::<Vec<_>>()
        });
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 8);
        for path in &paths {
            assert_eq!(ReplayFile::load(path), Ok(replay.clone()));
        }
        assert!(paths.contains(&directory.join("now-standard.nsreplay.json")));
        assert_eq!(
            fs::read_dir(&directory).unwrap().count(),
            8,
            "no temporary file is left"
        );
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn another_format_version_is_refused_by_its_number() {
        let text = replay()
            .to_text()
            .replacen("\"format\": 1", "\"format\": 2", 1);
        let error = ReplayFile::parse(&text).unwrap_err();
        assert!(error.contains("format 2 is not supported"), "{error}");
        // A later format need not have this one's fields.
        assert!(
            ReplayFile::parse(r#"{"format": 9}"#)
                .unwrap_err()
                .contains("format 9")
        );
        assert!(
            ReplayFile::parse("{}")
                .unwrap_err()
                .contains("not a replay")
        );
    }
}
