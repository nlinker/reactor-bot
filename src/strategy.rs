//! The build order: what runs, when, with what handed over between steps.

use std::rc::Rc;

use bwapi::{Game, UnitType};

/// Game speed once the pool is up: the build-up runs at the fastest speed,
/// the match itself is watchable.
const LOCAL_SPEED: i32 = 1;

use crate::{
    intel::Intel,
    log::Logger,
    reactor::{Spawner, until},
    tasks::{BuildError, has_larva, recon, scout, send_drones_to_mine, train, wait_for, wait_then_morph},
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
    // Every starting drone goes to a patch on its own: the gather cycle
    // keeps running until the engine or we say otherwise.
    send_drones_to_mine(game, &logger);

    // The overlord scouts the nearest enemy start location and turns back
    // at the first enemy seen.
    let overlord = wait_for(game, UnitType::ZERG_OVERLORD).await;
    spawner.spawn_logged(
        game,
        log.clone(),
        "scout",
        scout(game, overlord, log.clone(), intel.clone()),
    );

    // The pool: the minerals, the drone, the trip. Only then are the
    // minerals spent.
    let pool = wait_then_morph(game, UnitType::ZERG_SPAWNING_POOL, &logger).await?;

    // One more drone: it will scout the corner the overlord does not.
    // Drones hatch from the hatchery, the pool cannot train.
    let hatchery = wait_for(game, UnitType::ZERG_HATCHERY).await;
    let drone = train(game, hatchery, UnitType::ZERG_DRONE, &logger).await?;
    spawner.spawn_logged(game, log.clone(), "recon", recon(game, drone, log.clone(), intel));

    until(game, |_| pool.is_completed()).await;
    logger.line(game.frame_count(), "pool: completed");
    game.set_local_speed(LOCAL_SPEED);

    // Zerglings out of every larva while the supply holds. The `+2` is one
    // zergling in the BWAPI halves; a full pair from one egg may push the
    // used supply over the total, the engine allows that for hatching eggs.
    let me = game.self_player().expect("the bot plays a match, not a replay");
    while has_larva(game) && me.supply_used() + 2 <= me.supply_total() {
        train(game, hatchery, UnitType::ZERG_ZERGLING, &logger).await?;
    }

    Ok(())
}
