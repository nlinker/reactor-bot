//! The build order: what runs, when, with what handed over between steps.

use std::rc::Rc;

use bwapi::{Game, UnitType};

use crate::{
    intel::Intel,
    log::Logger,
    reactor::{Spawner, until},
    tasks::{BuildError, mine, scout, train, wait_for, wait_then_morph},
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
    spawner.spawn(mine(game, logger.clone(), spawner.clone()));

    // The overlord scouts the nearest enemy start location and turns back
    // at the first enemy seen.
    let overlord = wait_for(game, UnitType::ZERG_OVERLORD).await;
    spawner.spawn_logged(game, log.clone(), "scout", scout(game, overlord, log.clone(), intel));

    // The pool: the minerals, the drone, the trip. Only then are the
    // minerals spent.
    let pool = wait_then_morph(game, UnitType::ZERG_SPAWNING_POOL, &logger).await?;

    // One more drone: it will scout the corner the overlord does not.
    // Drones hatch from the hatchery, the pool cannot train.
    let hatchery = wait_for(game, UnitType::ZERG_HATCHERY).await;
    let egg = train(game, hatchery, UnitType::ZERG_DRONE).await?;
    logger.line(game.frame_count(), "drone: ordered");
    // The future drone rides inside the egg, hatching makes it a real unit.
    let drone = egg.build_unit().expect("an egg always carries a unit");
    until(game, |_| drone.exists() && drone.is_completed()).await;
    logger.line(game.frame_count(), "drone: hatched");

    until(game, |_| pool.is_completed()).await;
    logger.line(game.frame_count(), "pool: completed");

    Ok(())
}
