//! The build order: what runs, when, with what handed over between steps.

use std::rc::Rc;

use bwapi::{Game, Unit, UnitType};

/// Game speed once the pool is up: the build-up runs at the fastest speed,
/// the match itself is watchable.
const LOCAL_SPEED: i32 = 1;

use crate::{
    intel::Intel,
    log::Logger,
    reactor::{Spawner, sleep, until},
    tasks::{
        BuildError, morph_larva, own_units, recon, scout, send_drones_to_mine, train, unit_ids, wait_for,
        wait_then_morph,
    },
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

    until(game, |_| pool.is_completed()).await;
    logger.line(game.frame_count(), "pool: completed");
    game.set_local_speed(LOCAL_SPEED);

    // The rush: six zerglings out of the three larvae. Each larva is told
    // explicitly - the hatchery-wide train would route every order to the
    // same first larva. The `+2` is one zergling in the BWAPI halves, the
    // reserve of one egg; the hatched pairs are allowed to push the used
    // supply over the total.
    let me = game.self_player().expect("the bot plays a match, not a replay");
    let ling = UnitType::ZERG_ZERGLING;
    let larvae: Vec<Unit<'_>> = own_units(game)
        .filter(|unit| unit.unit_type() == UnitType::ZERG_LARVA)
        .take(3)
        .collect();
    for larva in larvae {
        until(game, |_| {
            me.minerals() >= ling.mineral_price() && me.supply_used() + ling.supply_required() <= me.supply_total()
        })
        .await;
        if let Err(error) = morph_larva(game, larva, ling, &logger).await {
            logger.line(game.frame_count(), &format!("lings: stopped: {error}"));
            break;
        }
    }
    // The eggs appear after the latency frame, the census waits them out.
    sleep(game, 100).await;
    logger.line(
        game.frame_count(),
        &format!("lings: eggs {}", unit_ids(game, UnitType::ZERG_EGG)),
    );

    // One more drone: it scouts the corner the lings do not walk through,
    // then joins the miners. Drones hatch from the hatchery, the pool
    // cannot train.
    let hatchery = wait_for(game, UnitType::ZERG_HATCHERY).await;
    let drone = train(game, hatchery, UnitType::ZERG_DRONE, &logger).await?;
    spawner.spawn_logged(game, log.clone(), "recon", recon(game, drone, log.clone(), intel));

    // The census: how many lings actually walk out of the rush.
    logger.line(
        game.frame_count(),
        &format!("lings: alive {}", unit_ids(game, UnitType::ZERG_ZERGLING)),
    );

    Ok(())
}
