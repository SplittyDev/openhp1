//! Importing a game from its original disc on a background thread.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};

use anyhow::{Result, anyhow};
use openhp1_installer::{Error, GameDisc};
use openhp1_package::{
    GameInstallation, GameSettings, configure_game_installation, open_game_installation,
};

/// Folder below the settings folder that holds the imported game.
const GAME_FOLDER: &str = "Game";

/// A running import. Dropping it cancels the import and waits for it to
/// clean up.
pub(crate) struct ImportJob {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<Result<GameInstallation>>>,
}

#[derive(Default)]
struct Shared {
    bytes: AtomicU64,
    total: AtomicU64,
    cancelled: AtomicBool,
}

impl ImportJob {
    /// Unpacks `disc` into the game's settings folder and makes it the
    /// configured installation. `repaint` runs whenever there is news.
    pub(crate) fn start(
        disc: GameDisc,
        settings: GameSettings,
        repaint: impl Fn() + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let thread = thread::spawn({
            let shared = Arc::clone(&shared);
            move || {
                let result = import(&disc, &settings, &shared, &repaint);
                repaint();
                result
            }
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }

    /// Completed share of the import, from 0 to 1.
    pub(crate) fn progress(&self) -> f32 {
        let total = self.shared.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        (self.shared.bytes.load(Ordering::Relaxed) as f64 / total as f64) as f32
    }

    pub(crate) fn cancel(&self) {
        self.shared.cancelled.store(true, Ordering::Relaxed);
    }

    /// The result once the import has ended.
    pub(crate) fn finished(&mut self) -> Option<Result<GameInstallation>> {
        let thread = self.thread.take_if(|thread| thread.is_finished())?;
        Some(
            thread
                .join()
                .unwrap_or_else(|_| Err(anyhow!("the import stopped unexpectedly"))),
        )
    }
}

impl Drop for ImportJob {
    fn drop(&mut self) {
        self.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn import(
    disc: &GameDisc,
    settings: &GameSettings,
    shared: &Shared,
    repaint: &impl Fn(),
) -> Result<GameInstallation> {
    let destination: PathBuf = std::path::absolute(settings.dir().join(GAME_FOLDER))?;
    let game = disc.unpack(&destination, |progress| {
        if shared.cancelled.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        shared.bytes.store(progress.bytes, Ordering::Relaxed);
        shared.total.store(progress.total, Ordering::Relaxed);
        repaint();
        Ok(())
    })?;
    // Only a game that loads may replace an earlier import.
    let language = open_game_installation(settings, game.path())?
        .language()
        .to_owned();
    let root = game.commit()?;
    Ok(configure_game_installation(
        settings,
        root,
        Some(&language),
    )?)
}
