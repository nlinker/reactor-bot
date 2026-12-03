//! The strategy as async tasks. A task sees the game through `Game` and
//! owned queries only, see the plan's frame rule.

use std::{cell::RefCell, collections::HashMap, fmt, rc::Rc};

use bwapi::{Error, Game, Position, TilePosition, Unit, UnitQuery, UnitType};

use crate::{
    intel::{Enemy, Intel},
    log::Logger,
    reactor::{Spawner, next_frame, sleep, until},
};

/// Frames between heartbeat lines.
const HEARTBEAT_FRAMES: i32 = 600;

/// Frames between mining status lines.
const STATUS_FRAMES: i32 = 600;

/// Maximum distance from an owned resource depot to a mineral patch (pixels).
const MINERAL_DEPOT_RADIUS: i32 = 10 * 32;

/// Pause before a gather order is tried again after a failure.
const RETRY_FRAMES: i32 = 300;

/// Pause before a build place is looked for again when none fits.
const PLACE_RETRY_FRAMES: i32 = 24;

/// Logs a line now and then: proof that the reactor ticks.
pub async fn heartbeat<'game>(game: Game<'game>, logger: Rc<Logger>) {
    loop {
        logger.line(game.frame_count(), "reactor: heartbeat");
        sleep(game, HEARTBEAT_FRAMES).await;
    }
}

/// Mining: every own drone gets a miner task of its own.
pub async fn mine<'game>(game: Game<'game>, logger: Rc<Logger>, spawner: Spawner<'game>) {
    let patches: Rc<RefCell<Patches<'game>>> = Rc::new(RefCell::new(Patches::default()));
    let mut miners: Vec<Unit<'game>> = Vec::new();
    let mut next_status = 0;
    loop {
        let frame = game.frame_count();
        let drones: Vec<Unit<'game>> = own_drones(game).collect();
        let newcomers: Vec<Unit<'game>> = drones.iter().copied().filter(|drone| !miners.contains(drone)).collect();
        for drone in newcomers {
            miners.push(drone);
            spawner.spawn(miner(game, drone, Rc::clone(&patches), logger.clone()));
        }
        if frame >= next_status {
            next_status = frame + STATUS_FRAMES;
            let free = drones.iter().filter(|drone| is_free(game, **drone)).count();
            logger.line(frame, &format!("mine: drones {}, free {}", drones.len(), free));
        }
        next_frame().await;
    }
}

/// One drone: whenever it is free, it takes the nearest free patch by a
/// completed own depot and mines it. Ends when the drone is no more a drone.
async fn miner<'game>(game: Game<'game>, drone: Unit<'game>, patches: Rc<RefCell<Patches<'game>>>, logger: Rc<Logger>) {
    let mut claim: Option<Claim<'game>> = None;
    while is_drone(drone) {
        until(game, |game| is_free(game, drone) || !is_drone(drone)).await;
        if !is_drone(drone) {
            break;
        }
        // Free again: an interruption or a depleted patch. The old patch is up for grabs.
        if claim.take().is_some() {
            logger.line(
                game.frame_count(),
                &format!("mine: drone #{} left its patch", drone.id()),
            );
        }
        let Some(new_claim) = Patches::claim(&patches, game, drone) else {
            next_frame().await;
            continue;
        };
        if let Err(error) = drone.gather(new_claim.patch) {
            logger.line(
                game.frame_count(),
                &format!("mine: drone #{} gather failed: {error}", drone.id()),
            );
            sleep(game, RETRY_FRAMES).await;
        } else {
            let tile = new_claim.patch.tile_position();
            logger.line(
                game.frame_count(),
                &format!("mine: drone #{} goes to the patch at {},{}", drone.id(), tile.x, tile.y),
            );
            claim = Some(new_claim);
        }
    }
}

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

/// The overlord scout: toward the nearest enemy start location, turn back
/// at the first enemy sighted or once a start location enters sight.
async fn scout<'game>(
    game: Game<'game>,
    overlord: Unit<'game>,
    log: Rc<Logger>,
    intel: Intel,
) -> Result<(), ScoutError> {
    let home = overlord.position();
    let target = sight_point(game, home);
    log.line(
        game.frame_count(),
        &format!(
            "scout: home {},{} sight {} target {},{}",
            home.x,
            home.y,
            UnitType::ZERG_OVERLORD.sight_range(),
            target.x,
            target.y
        ),
    );
    let mine = game
        .self_player()
        .expect("the bot plays a match, not a replay")
        .start_location();
    let locations = game
        .start_locations()
        .iter()
        .map(|tile| format!("{},{}{}", tile.x, tile.y, if *tile == mine { "*" } else { "" }))
        .collect::<Vec<_>>()
        .join(" ");
    log.line(game.frame_count(), &format!("scout: start locations {locations}"));
    let seen = move_to(game, overlord, target, &log, |game| {
        enemy_in_sight(game, overlord).map_or_else(
            || start_location_in_sight(game, overlord).map(Seen::Location),
            |enemy| Some(Seen::Enemy(enemy)),
        )
    })
    .await?;
    match seen {
        Some(Seen::Enemy(enemy)) => {
            let sighted = Enemy { location: enemy.tile_position(), race: enemy.player().race() };
            intel.note_enemy(sighted);
            log.line(
                game.frame_count(),
                &format!(
                    "scout: enemy sighted at {},{}, race {}",
                    sighted.location.x,
                    sighted.location.y,
                    sighted.race.name()
                ),
            );
        }
        Some(Seen::Location(tile)) => {
            log.line(
                game.frame_count(),
                &format!("scout: start location {},{} checked, nothing sighted", tile.x, tile.y),
            );
        }
        None => log.line(game.frame_count(), "scout: start location checked, nothing sighted"),
    }
    move_to(game, overlord, home, &log, |_| None::<TilePosition>).await?;
    log.line(
        game.frame_count(),
        &format!("scout: overlord #{} back home", overlord.id()),
    );
    Ok(())
}

/// What ends the scout's outbound trip: an enemy unit in sight, or an
/// empty enemy start location coming into sight.
enum Seen<'game> {
    Enemy(Unit<'game>),
    Location(TilePosition),
}

/// The first enemy start location within the overlord's sight. Our own one
/// is excluded: the overlord spawns inside its sight range.
fn start_location_in_sight<'game>(game: Game<'game>, overlord: Unit<'game>) -> Option<TilePosition> {
    // `sight_range` is already in pixels.
    let sight = UnitType::ZERG_OVERLORD.sight_range();
    let mine = game
        .self_player()
        .expect("the bot plays a match, not a replay")
        .start_location();
    game.start_locations()
        .iter()
        .copied()
        .filter(|tile| *tile != mine)
        .find(|tile| {
            overlord
                .position()
                .distance_squared(Position::new(tile.x * 32 + 16, tile.y * 32 + 16))
                <= sight * sight
        })
}

/// Orders the unit to move and awaits the whole trip. The order being
/// refused and the unit dying mid-trip are errors; the trip ends with the
/// first value `watch` yields on the way, or `None` once the unit idles at
/// the target.
async fn move_to<'game, T>(
    game: Game<'game>,
    unit: Unit<'game>,
    target: Position,
    log: &Logger,
    mut watch: impl FnMut(Game<'game>) -> Option<T>,
) -> Result<Option<T>, ScoutError> {
    let id = unit.id();
    unit.move_to(target).map_err(ScoutError::Order)?;
    log.line(
        game.frame_count(),
        &format!("scout: overlord #{id} goes to {},{}", target.x, target.y),
    );
    until(game, |game| {
        !unit.exists() || is_idle_now(game, unit) || watch(game).is_some()
    })
    .await;
    if !unit.exists() {
        return Err(ScoutError::Lost(id));
    }
    Ok(watch(game))
}

/// Why the scout stops: the move order was refused or the overlord died
/// mid-trip.
enum ScoutError {
    Order(Error),
    Lost(i32),
}

impl fmt::Display for ScoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScoutError::Order(error) => write!(f, "move failed: {error}"),
            ScoutError::Lost(id) => write!(f, "overlord #{id} lost"),
        }
    }
}

/// Waits for an own unit of the type and hands it over.
async fn wait_for<'game>(game: Game<'game>, unit_type: UnitType) -> Unit<'game> {
    until(game, |game| own_unit(game, unit_type).is_some()).await;
    own_unit(game, unit_type).expect("waited for this unit")
}

/// Builds a structure a drone morphs into, near the start location. Waits
/// for the minerals, sends a drone, returns once the morph has started:
/// only then are the minerals spent. A builder lost on the way or a dead
/// order starts the wait again.
pub async fn build<'game>(game: Game<'game>, unit_type: UnitType, logger: &Logger) -> Unit<'game> {
    let name = unit_type.name();
    let me = game.self_player().expect("the bot plays a match, not a replay");
    loop {
        if let Some(building) = own_unit(game, unit_type) {
            return building;
        }
        until(game, |game| can_afford(game, unit_type)).await;
        let Some(builder) = pick_builder(game) else {
            next_frame().await;
            continue;
        };
        let start = me.start_location();
        let tile = game.build_location_with(unit_type, start, 64, unit_type.requires_creep());
        if !game.can_build_here_with(tile, unit_type, Some(builder), false) {
            sleep(game, PLACE_RETRY_FRAMES).await;
            continue;
        }
        let frame = game.frame_count();
        if let Err(error) = builder.build(unit_type, tile) {
            logger.line(frame, &format!("{name}: failed: {error}"));
            next_frame().await;
            continue;
        }
        logger.line(
            frame,
            &format!(
                "{name}: ordered, minerals {}, builder #{}, tile {},{}",
                me.minerals(),
                builder.id(),
                tile.x,
                tile.y
            ),
        );
        // The trip to the tile.
        loop {
            next_frame().await;
            let frame = game.frame_count();
            if builder.unit_type() == unit_type {
                logger.line(frame, &format!("{name}: started"));
                return builder;
            }
            if !builder.exists() {
                logger.line(frame, &format!("{name}: builder #{} lost", builder.id()));
                break;
            }
            // Idle again with no fresh order: the order died on the way.
            if is_free(game, builder) {
                logger.line(frame, &format!("{name}: order died"));
                break;
            }
        }
    }
}

/// A drone to build with: completed and not morphing, the one nearest to
/// the start location. Pulled off mining if need be.
fn pick_builder<'game>(game: Game<'game>) -> Option<Unit<'game>> {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    let start = me.start_location();
    let home = Position::new(start.x * 32, start.y * 32);
    own_drones(game)
        .filter(|drone| drone.is_completed() && !drone.is_morphing())
        .min_by_key(|drone| drone.distance_to_position(home))
}

/// Enough minerals and gas for the type.
fn can_afford(game: Game<'_>, unit_type: UnitType) -> bool {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    me.minerals() >= unit_type.mineral_price() && me.gas() >= unit_type.gas_price()
}

/// The first own unit of the type, a building under construction included.
fn own_unit<'game>(game: Game<'game>, unit_type: UnitType) -> Option<Unit<'game>> {
    own_units(game).find(|unit| unit.unit_type() == unit_type)
}

/// A completed own depot: the drones mine from here.
fn is_completed_depot(unit: Unit<'_>) -> bool {
    unit.is_completed() && unit.unit_type().is_resource_depot()
}

/// The mineral patches by the completed own depots and the drones on each.
#[derive(Default)]
struct Patches<'game> {
    drones: HashMap<Unit<'game>, usize>,
}

impl<'game> Patches<'game> {
    /// The nearest patch to the drone without a drone on it, else the nearest
    /// one. Counts the drone on it until the claim is dropped.
    fn claim(patches: &Rc<RefCell<Self>>, game: Game<'game>, drone: Unit<'game>) -> Option<Claim<'game>> {
        let patches_by_depot = patches_by_depot(game);
        let nearest = |free: bool| {
            patches_by_depot
                .iter()
                .copied()
                .filter(|patch| !free || patches.borrow().drones.get(patch).is_none_or(|&n| n == 0))
                .min_by_key(|&patch| drone.distance_to_unit(patch))
        };
        let patch = nearest(true).or_else(|| nearest(false))?;
        *patches.borrow_mut().drones.entry(patch).or_default() += 1;
        Some(Claim { patches: Rc::clone(patches), patch })
    }
}

/// A drone's claim on a patch: the patch counts as taken until the claim is dropped.
struct Claim<'game> {
    patches: Rc<RefCell<Patches<'game>>>,
    patch: Unit<'game>,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let mut patches = self.patches.borrow_mut();
        if let Some(drones) = patches.drones.get_mut(&self.patch) {
            *drones = drones.saturating_sub(1);
            if *drones == 0 {
                patches.drones.remove(&self.patch);
            }
        }
    }
}

/// Still a drone: one that morphed into a building is no longer a drone.
fn is_drone(unit: Unit<'_>) -> bool {
    unit.exists() && unit.unit_type().is_worker()
}

/// A drone nobody ordered recently: free to mine or to build.
fn is_free(game: Game<'_>, unit: Unit<'_>) -> bool {
    is_drone(unit) && unit.is_completed() && !unit.is_morphing() && is_idle_now(game, unit)
}

/// Idle with no fresh order: a command applies after `latency_frames` frames,
/// until then the unit still reads as idle.
fn is_idle_now(game: Game<'_>, unit: Unit<'_>) -> bool {
    unit.is_idle() && unit.last_command_frame() + game.latency_frames() <= game.frame_count()
}

/// The closest point to `from` at which the nearest enemy start location
/// enters the overlord's sight: on the straight line to it, one sight
/// range short of the location. Start locations share the map side with
/// each other, so the line runs along the side instead of cutting through
/// the middle, and the location is seen from it without flying over it.
fn sight_point(game: Game<'_>, from: Position) -> Position {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    // `sight_range` is already in pixels.
    let sight = UnitType::ZERG_OVERLORD.sight_range();
    let nearest = game
        .start_locations()
        .iter()
        .filter(|tile| **tile != me.start_location())
        .map(|tile| Position::new(tile.x * 32 + 16, tile.y * 32 + 16))
        .min_by_key(|cand| from.distance_squared(*cand))
        .expect("a start location besides our own");
    let dx = f64::from(from.x - nearest.x);
    let dy = f64::from(from.y - nearest.y);
    let dist = dx.hypot(dy);
    // Already seen: the sight point is the location itself.
    if dist <= f64::from(sight) {
        return nearest;
    }
    let k = f64::from(sight) / dist;
    Position::new(nearest.x + (dx * k) as i32, nearest.y + (dy * k) as i32)
}

/// The first enemy unit or building in the overlord's sight.
fn enemy_in_sight<'game>(game: Game<'game>, overlord: Unit<'game>) -> Option<Unit<'game>> {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    overlord
        .units_in_radius(UnitType::ZERG_OVERLORD.sight_range())
        .find(|unit| unit.exists() && unit.player().is_enemy(me))
}

/// The own units that exist.
fn own_units<'game>(game: Game<'game>) -> impl Iterator<Item = Unit<'game>> + 'game {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    all_units(game).filter(move |unit| unit.exists() && unit.player() == me)
}

fn own_drones<'game>(game: Game<'game>) -> impl Iterator<Item = Unit<'game>> + 'game {
    own_units(game).filter(|unit| unit.unit_type().is_worker())
}

/// The mineral patches by the completed own depots.
fn patches_by_depot<'game>(game: Game<'game>) -> Vec<Unit<'game>> {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    let units: Vec<Unit<'game>> = all_units(game).filter(|unit| unit.exists()).collect();
    let near_depot = |patch: Unit<'game>| {
        units.iter().any(|unit| {
            unit.player() == me
                && unit.is_completed()
                && unit.unit_type().is_resource_depot()
                && unit.distance_to_unit(patch) < MINERAL_DEPOT_RADIUS
        })
    };
    units
        .iter()
        .copied()
        .filter(|patch| patch.unit_type().is_mineral_field() && near_depot(*patch))
        .collect()
}

/// Every unit of the map in one owned query: the radius covers the map.
fn all_units<'game>(game: Game<'game>) -> UnitQuery<'game> {
    let (width, height) = (game.map_width(), game.map_height());
    game.units_in_radius(Position::new(width * 16, height * 16), width.max(height) * 32)
}
