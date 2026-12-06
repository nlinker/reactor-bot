//! The build order: what runs, when, with what handed over between steps.

use std::rc::Rc;

use bwapi::{Game, UnitType};

use crate::{
    intel::Intel,
    log::Logger,
    reactor::{Spawner, until},
    tasks::{BuildError, attack, lings, recon, scout, select_unit, send_drones_to_mine, train, wait_then_morph},
    treasury::Treasury,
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
    // The spending order of the match: the lings claim their minerals and
    // supply first, the workers wait for them, the buildings wait for all.
    let treasury = Treasury::default();

    // Every starting drone goes to a patch on its own: the gather cycle
    // keeps running until the engine or we say otherwise.
    send_drones_to_mine(game, &logger);

    // The overlord scouts the nearest enemy start location and turns back
    // at the first enemy seen.
    let overlord = select_unit(game, UnitType::ZERG_OVERLORD).await;
    spawner.spawn_with_log(
        game,
        log.clone(),
        "scout",
        scout(game, overlord, log.clone(), intel.clone()),
    );

    // The pool: the minerals, the drone, the trip. Only then are the
    // minerals spent.
    let pool = wait_then_morph(game, UnitType::ZERG_SPAWNING_POOL, &treasury, &logger).await?;

    // One more drone: it is trained while the pool is still building, so
    // the scout flies long before the enemy rush arrives. The train waits
    // for a larva and the minerals on its own.
    let hatchery = select_unit(game, UnitType::ZERG_HATCHERY).await;
    let drone = train(game, hatchery, UnitType::ZERG_DRONE, &treasury, &logger).await?;
    spawner.spawn_with_log(
        game,
        log.clone(),
        "recon",
        recon(game, drone, log.clone(), intel.clone()),
    );

    until(game, |_| pool.is_completed()).await;
    logger.line(game.frame_count(), "pool: completed");

    // The army tasks run from here on: the lings machine turns every
    // larva into a pair while the supply holds, the attack task sends the
    // lings at the enemy as soon as it is known. They live beside the
    // strategy, whatever happens to it later.
    spawner.spawn(lings(game, treasury.clone(), logger.clone()));
    spawner.spawn(attack(game, log.clone(), intel.clone()));

    Ok(())
}
