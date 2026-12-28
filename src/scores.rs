//! The Top-10 leaderboard. Ranking is shared by both hosts; only the storage differs: a JSON
//! file here on desktop, and `localStorage` through web/hud.js in the browser.

use crate::sim::GameSim;
use crate::types::{GameMode, ScoreEntry};

pub const MAX_SCORES: usize = 10;

#[derive(Debug, Default)]
pub struct Leaderboard {
    /// Highest first, at most `MAX_SCORES`.
    entries: Vec<ScoreEntry>,
    /// The current run has ended and is on record.
    recorded: bool,
    new_high_score: bool,
}

impl Leaderboard {
    /// Add saved entries. Malformed ones are skipped; `None` if `json` is not a list at all.
    pub fn merge_json(&mut self, json: &str) -> Option<()> {
        let saved: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
        for entry in saved.into_iter().filter_map(|v| serde_json::from_value(v).ok()) {
            if !self.entries.contains(&entry) {
                self.insert(entry);
            }
        }
        Some(())
    }

    pub fn to_json(&self) -> String {
        serde_json::json!(self.entries).to_string()
    }

    pub fn entries(&self) -> &[ScoreEntry] {
        &self.entries
    }

    /// The run that just ended beat every earlier one.
    pub fn is_new_high_score(&self) -> bool {
        self.new_high_score
    }

    /// Keep `entry` if it makes the Top 10. On a tie the older entry stays ahead.
    pub fn insert(&mut self, entry: ScoreEntry) -> bool {
        let rank = self.entries.partition_point(|e| {
            (e.score, std::cmp::Reverse(e.timestamp_sec))
                >= (entry.score, std::cmp::Reverse(entry.timestamp_sec))
        });
        self.entries.insert(rank, entry);
        self.entries.truncate(MAX_SCORES);
        rank < MAX_SCORES
    }

    /// Call after every step: records a run once, when it ends. True if the board changed.
    pub fn observe(&mut self, sim: &GameSim, now_sec: u64) -> bool {
        let victory = match sim.mode() {
            GameMode::Victory => true,
            GameMode::Gameover => false,
            _ => {
                self.recorded = false;
                self.new_high_score = false;
                return false;
            }
        };
        if std::mem::replace(&mut self.recorded, true) {
            return false;
        }
        let stats = sim.stats();
        let best = self.entries.first().map_or(0, |e| e.score);
        self.new_high_score = stats.score > best;
        self.insert(ScoreEntry {
            callsign: callsign(now_sec),
            score: stats.score,
            shift: sim.shift_number(),
            play_mode: sim.play_mode(),
            bots: stats.bots_destroyed,
            victory,
            timestamp_sec: now_sec,
        })
    }
}

/// A made-up name for a run, so the board never shows anything personal.
fn callsign(seed: u64) -> String {
    const NAMES: [&str; 12] = [
        "ANVIL", "BOLT", "COBALT", "DYNAMO", "EMBER", "FLUX", "GASKET", "HALON", "IRON", "PISTON",
        "RIVET", "TORQUE",
    ];
    let mixed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
    let name = NAMES[(mixed % NAMES.len() as u64) as usize];
    format!("{name}-{:02}", mixed / NAMES.len() as u64 % 100)
}

#[cfg(not(target_arch = "wasm32"))]
pub use file::ScoreFile;

#[cfg(not(target_arch = "wasm32"))]
mod file {
    use super::Leaderboard;
    use anyhow::{Context, Result};
    use std::path::{Path, PathBuf};

    /// Where the desktop build keeps the leaderboard.
    pub struct ScoreFile(Option<PathBuf>);

    impl ScoreFile {
        /// `~/.local/share/survive/scores.json`, or nowhere if there is no home directory.
        pub fn in_home() -> Self {
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
            ScoreFile(
                home.filter(|home| !home.is_empty())
                    .map(|home| Path::new(&home).join(".local/share/survive/scores.json")),
            )
        }

        #[cfg(test)]
        pub fn at(path: PathBuf) -> Self {
            ScoreFile(Some(path))
        }

        /// Read the saved board. Problems are logged and leave the board empty.
        pub fn load(&self) -> Leaderboard {
            let mut board = Leaderboard::default();
            let Some(path) = &self.0 else {
                return board;
            };
            match std::fs::read_to_string(path) {
                Ok(json) if board.merge_json(&json).is_none() => {
                    // Set the damaged file aside rather than overwrite it with the next save.
                    let aside = path.with_extension("json.damaged");
                    log::warn!("{} is damaged; moving it to {}", path.display(), aside.display());
                    if let Err(e) = std::fs::rename(path, aside) {
                        log::warn!("moving the damaged scores: {e}");
                    }
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    log::warn!("reading {}: {e}", path.display());
                }
                _ => {}
            }
            board
        }

        /// Write through a temporary file, so a crash cannot leave a half-written board.
        pub fn save(&self, board: &Leaderboard) -> Result<()> {
            let Some(path) = &self.0 else {
                return Ok(());
            };
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
            }
            let temp = path.with_extension("json.tmp");
            std::fs::write(&temp, board.to_json())
                .and_then(|()| std::fs::rename(&temp, path))
                .with_context(|| format!("writing {}", path.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn entry(score: u32, timestamp_sec: u64) -> ScoreEntry {
        ScoreEntry {
            callsign: callsign(timestamp_sec),
            score,
            shift: 1,
            play_mode: crate::types::PlayMode::Endless,
            bots: 0,
            victory: false,
            timestamp_sec,
        }
    }

    fn scores(board: &Leaderboard) -> Vec<u32> {
        board.entries().iter().map(|e| e.score).collect()
    }

    #[test]
    fn board_is_sorted_and_keeps_ten() {
        let mut board = Leaderboard::default();
        for (i, score) in [300, 1200, 50, 700, 900, 100, 800, 400, 600, 500].into_iter().enumerate() {
            assert!(board.insert(entry(score, i as u64)));
        }
        assert!(!board.insert(entry(40, 90)), "too low to rank");
        assert!(board.insert(entry(1000, 91)));
        assert_eq!(scores(&board), [1200, 1000, 900, 800, 700, 600, 500, 400, 300, 100]);

        assert!(board.insert(entry(1200, 92)));
        assert_eq!(board.entries()[0].timestamp_sec, 1, "the earlier of two equals leads");
        assert_eq!(board.entries()[1].timestamp_sec, 92);
    }

    #[test]
    fn json_round_trips_and_skips_bad_entries() {
        let mut board = Leaderboard::default();
        board.insert(entry(10, 1));
        board.insert(entry(20, 2));
        let mut copy = Leaderboard::default();
        copy.merge_json(&board.to_json()).unwrap();
        copy.merge_json(&board.to_json()).unwrap(); // merging again adds nothing
        assert_eq!(copy.entries(), board.entries());

        let mixed = r#"[{"score":-1}, 7, {"callsign":"RIVET-01","score":5,"shift":1,"bots":0,"victory":false,"timestampSec":3}]"#;
        let mut board = Leaderboard::default();
        board.merge_json(mixed).unwrap();
        assert_eq!(scores(&board), [5]);
        assert_eq!(board.entries()[0].play_mode, crate::types::PlayMode::Endless, "from before the campaign");
        assert!(board.merge_json("not json").is_none());
    }

    #[test]
    fn a_run_is_recorded_once_and_only_a_better_one_is_a_high_score() {
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        let mut sim = GameSim::new_endless(&assets).unwrap();
        let mut board = Leaderboard::default();
        board.insert(entry(2500, 1));
        // Restoring the breaker charges the beacon by 24%, so five of them win.
        let win = |sim: &mut GameSim| (0..5).for_each(|_| sim.set_demo_breaker(false));

        assert!(!board.observe(&sim, 2));
        sim.start_game();
        assert!(!board.observe(&sim, 3));
        win(&mut sim);
        assert!(board.observe(&sim, 4));
        assert!(board.is_new_high_score());
        assert!(!board.observe(&sim, 5), "recorded once");
        assert_eq!(scores(&board), [4500, 2500]);
        assert!(board.entries()[0].victory);

        sim.restart_game();
        assert!(!board.observe(&sim, 6));
        assert!(!board.is_new_high_score());
        win(&mut sim);
        assert!(board.observe(&sim, 7));
        assert!(!board.is_new_high_score(), "equalling the best is not beating it");
    }

    #[test]
    fn file_survives_a_restart_and_damage() {
        let dir = std::env::temp_dir().join(format!("survive-scores-{}", std::process::id()));
        let path = dir.join("nested/scores.json");
        let file = ScoreFile::at(path.clone());
        assert!(file.load().entries().is_empty());

        let mut board = Leaderboard::default();
        board.insert(entry(70, 1));
        file.save(&board).unwrap();
        assert_eq!(file.load().entries(), board.entries());

        std::fs::write(&path, "{oops").unwrap();
        assert!(file.load().entries().is_empty());
        assert!(path.with_extension("json.damaged").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
