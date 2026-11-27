//! The strategy as async tasks. A task sees the game through `Game` and
//! owned queries only, see the plan's frame rule.

use std::rc::Rc;

use bwapi::{Error, Game, Position, Unit, UnitQuery};

use crate::{
    log::Logger,
    reactor::{next_frame, sleep},
};

/// Frames between heartbeat lines.
const HEARTBEAT_FRAMES: i32 = 600;

/// Maximum distance from an owned resource depot to a mineral patch (pixels).
const MINERAL_DEPOT_RADIUS: i32 = 10 * 32;

/// Frames between mining status lines.
const STATUS_FRAMES: i32 = 600;

/// Logs a line now and then: proof that the reactor ticks.
pub async fn heartbeat<'game>(game: Game<'game>, logger: Rc<Logger>) {
    loop {
        logger.line(game.frame_count(), "reactor: heartbeat");
        sleep(game, HEARTBEAT_FRAMES).await;
    }
}

/// Mining: every free drone goes to the nearest untaken patch by a completed
/// own depot, one patch per drone per frame, so the drones spread. A busy
/// drone keeps its order: gathering cycles by itself.
pub async fn mine<'game>(game: Game<'game>, logger: Rc<Logger>) {
    let mut next_status = 0;
    loop {
        let frame = game.frame_count();
        let mining = order_miners(game);
        if frame >= next_status {
            next_status = frame + STATUS_FRAMES;
            let status = match mining.failed {
                Some(error) => format!("mine: drones {}, free {}, failed: {error}", mining.drones, mining.free),
                None => format!("mine: drones {}, free {}", mining.drones, mining.free),
            };
            logger.line(frame, &status);
        }
        next_frame().await;
    }
}

/// One frame of mining orders.
struct Mining {
    drones: usize,
    /// Drones that needed an order before this frame's orders.
    free: usize,
    /// The error of a gather order, if one failed.
    failed: Option<Error>,
}

fn order_miners<'game>(game: Game<'game>) -> Mining {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    let units: Vec<Unit<'game>> = all_units(game).filter(|u| u.exists()).collect();
    let depots: Vec<Unit<'game>> = units
        .iter()
        .copied()
        .filter(|u| u.player() == me && u.is_completed() && u.unit_type().is_resource_depot())
        .collect();
    let near_depot = |patch: Unit<'game>| {
        depots
            .iter()
            .any(|depot| depot.distance_to_unit(patch) < MINERAL_DEPOT_RADIUS)
    };
    let patches = || {
        units
            .iter()
            .copied()
            .filter(|patch| patch.unit_type().is_mineral_field() && near_depot(*patch))
    };

    let mut taken: Vec<Unit<'game>> = Vec::new();
    let mut mining = Mining { drones: 0, free: 0, failed: None };
    for drone in units
        .iter()
        .copied()
        .filter(|u| u.player() == me && u.unit_type().is_worker())
    {
        mining.drones += 1;
        if !is_free(game, drone) {
            continue;
        }
        mining.free += 1;
        let patch = patches()
            .filter(|patch| !taken.contains(patch))
            .min_by_key(|&patch| drone.distance_to_unit(patch))
            // Every patch has a worker: share the nearest one.
            .or_else(|| patches().min_by_key(|&patch| drone.distance_to_unit(patch)));
        let Some(patch) = patch else { continue };
        if !taken.contains(&patch) {
            taken.push(patch);
        }
        if let Err(error) = drone.gather(patch) {
            mining.failed = Some(error);
        }
    }
    mining
}

/// A drone nobody ordered recently: a command applies after `latency_frames`
/// frames, until then the drone still reads as idle.
fn is_free(game: Game<'_>, unit: Unit<'_>) -> bool {
    unit.is_completed()
        && !unit.is_morphing()
        && unit.is_idle()
        && unit.last_command_frame() + game.latency_frames() <= game.frame_count()
}

/// Every unit of the map in one owned query: the radius covers the map.
fn all_units(game: Game) -> UnitQuery {
    let (width, height) = (game.map_width(), game.map_height());
    game.units_in_radius(Position::new(width * 16, height * 16), width.max(height) * 32)
}
