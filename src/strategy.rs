//! The build order: what runs, when, with what handed over between steps.

use std::rc::Rc;

use bwapi::{Game, UnitType};

use crate::{
    intel::Intel,
    log::Logger,
    reactor::{Spawner, until},
    tasks::{BuildError, mine, scout, wait_for, wait_then_morph},
};

/// The build order as one line: each step waits for what it needs, the
/// mining runs beside it from the first frame on. A failing step ends the
/// task, the error is logged at the spawn site.
pub async fn strategy<'game>(
    game: Game<'game>,
    logger: Rc<Logger>,
    spawner: Spawner<'game>,
    intel: Intel,
) -> Result<(), BuildError> {
    let log = logger.clone();
    let intel = intel.clone();
    spawner.spawn(mine(game, logger.clone(), spawner.clone()));

    // The overlord scouts the nearest enemy start location and turns back
    // at the first enemy seen.
    let overlord = wait_for(game, UnitType::ZERG_OVERLORD).await;
    spawner.spawn(async move {
        if let Err(e) = scout(game, overlord, log.clone(), intel).await {
            log.line(game.frame_count(), &format!("scout: {e}"));
        }
    });

    // The pool: the minerals, the drone, the trip. Only then are the
    // minerals spent.
    let pool = wait_then_morph(game, UnitType::ZERG_SPAWNING_POOL, &logger).await?;
    until(game, |_| pool.is_completed()).await;
    logger.line(game.frame_count(), "pool: completed");
    Ok(())
}
