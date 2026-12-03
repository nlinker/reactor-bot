//! The build order: what runs, when, with what handed over between steps.

use std::rc::Rc;

use bwapi::{Game, UnitType};

use crate::{
    intel::Intel,
    log::Logger,
    reactor::{Spawner, until},
    tasks::{build, is_completed_depot, mine, own_units, scout, wait_for},
};

/// The build order as one line: each step waits for what it needs, the
/// mining runs beside it from the first depot on.
pub async fn strategy<'game>(game: Game<'game>, logger: Rc<Logger>, spawner: Spawner<'game>, intel: Intel) {
    let log = logger.clone();
    let intel = intel.clone();
    // A completed depot to mine from.
    until(game, |game| own_units(game).any(is_completed_depot)).await;
    spawner.spawn(mine(game, logger.clone(), spawner.clone()));

    // The overlord scouts the nearest enemy start location and turns back
    // at the first enemy seen.
    let overlord = wait_for(game, UnitType::ZERG_OVERLORD).await;
    spawner.spawn(async move {
        if let Err(error) = scout(game, overlord, log.clone(), intel).await {
            log.line(game.frame_count(), &format!("scout: {error}"));
        }
    });

    // `build` waits for the 200 minerals and a drone by itself.
    let pool = build(game, UnitType::ZERG_SPAWNING_POOL, &logger).await;
    until(game, |_| pool.is_completed()).await;
    logger.line(game.frame_count(), "pool: completed");
}
