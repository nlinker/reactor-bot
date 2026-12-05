//! The strategy as async tasks. A task sees the game through `Game` and
//! owned queries only, see the plan's frame rule.

use std::{fmt, rc::Rc};

use bwapi::{Error, Game, Position, TilePosition, Unit, UnitQuery, UnitType};

use crate::{
    ENGAGE_SPEED,
    intel::{Enemy, Intel},
    log::Logger,
    micro::{is_fighter, kite_step, stride},
    reactor::{next_frame, sleep, until},
    treasury::{Priority, Treasury},
};

/// Frames between heartbeat lines.
const HEARTBEAT_FRAMES: i32 = 600;

/// Maximum distance from an owned resource depot to a mineral patch (pixels).
const MINERAL_DEPOT_RADIUS: i32 = 10 * 32;

/// How far the rally sits from the army target (pixels).
const RALLY_STANDOFF: i32 = 12 * 32;

/// How close a fighter must come to the pack to decide the fight (pixels).
const ENGAGE_REACH: i32 = 10 * 32;

/// When nothing is left in sight, every ling sweeps the enemy base square
/// on its own: five stops to a row, rows a stride apart, each ling
/// starting from its own stop and rotating through the grid. An idle ling
/// walks to its next stop - reached or given up on, either way it moves.
const SWEEP_SPAN: i32 = 16 * 32;
const SWEEP_STEP: i32 = 8 * 32;
const SWEEP_COLS: usize = 5;
const SWEEP_POINTS: usize = 25;

/// The pack near enough to the base to sweep instead of marching (pixels).
const SWEEP_REACH: i32 = 25 * 32;

/// The map-wide sweep: rows and columns a stride apart over the whole
/// map, expansions included. Dense enough to leave no ring unswept
/// between the base grid and the nearest map stops.
const SWEEP_MAP_STEP: i32 = 8 * 32;

/// The ring the pack closes on around a fighter (pixels). A zealot
/// inside it finds no gap to run for the shield battery through.
const SURROUND_RADIUS: i32 = 48;

/// The golden angle: spreads the lings' bearings evenly around the
/// fighter, stable per ling id while the target runs.
const GOLDEN_ANGLE: f64 = 2.399_963_229_728_653;

/// A zealot is worth about two lings: the pack bites when it outnumbers
/// the nearby fighters this many times over.
const GROUP_ODDS: usize = 2;

/// Frames between two commands to the same unit: BW refuses overly
/// frequent orders, and even accepted ones cancel attack swings.
const COMMAND_INTERVAL: i32 = 12;

/// Logs a line now and then: proof that the reactor ticks.
pub async fn heartbeat<'game>(game: Game<'game>, logger: Rc<Logger>) {
    loop {
        logger.line(game.frame_count(), "reactor: heartbeat");
        sleep(game, HEARTBEAT_FRAMES).await;
    }
}

/// Sends every current drone to a patch: a worker keeps its patch on its
/// own afterwards, so one order per drone is enough; the drones trained
/// later get no orders by default.
pub fn send_drones_to_mine<'game>(game: Game<'game>, logger: &Logger) {
    let mut taken: Vec<Unit<'game>> = Vec::new();
    for drone in own_drones(game) {
        send_drone_to_mine(game, drone, &mut taken, logger);
    }
}

/// Sends one drone to the nearest patch by a completed depot that no other
/// own drone is gathering from. A patch handed out earlier in the same call
/// counts as taken too, so a fresh distribution spreads over the patches.
/// A worker keeps its patch from the first gather on, and a refused order
/// is logged, not fatal.
pub fn send_drone_to_mine<'game>(game: Game<'game>, drone: Unit<'game>, taken: &mut Vec<Unit<'game>>, logger: &Logger) {
    let Some(patch) = patches_by_depot(game)
        .into_iter()
        .filter(|patch| !taken.contains(patch))
        .filter(|patch| !own_drones(game).any(|other| other.id() != drone.id() && other.order_target() == Some(*patch)))
        .min_by_key(|patch| drone.distance_to_unit(*patch))
    else {
        logger.line(
            game.frame_count(),
            &format!("mine: no free patch for drone #{}", drone.id()),
        );
        return;
    };
    taken.push(patch);
    if let Err(error) = drone.gather(patch) {
        logger.line(
            game.frame_count(),
            &format!("mine: drone #{} gather failed: {error}", drone.id()),
        );
    } else {
        let tile = patch.tile_position();
        logger.line(
            game.frame_count(),
            &format!("mine: drone #{} goes to the patch at {},{}", drone.id(), tile.x, tile.y),
        );
    }
}

/// Orders one larva to morph into the unit type. The hatchery-wide `train`
/// routes every order to the same first larva when issued in one frame, so
/// the rush morphs the larvae explicitly, one by one. The price and the
/// supply come from the treasury as an army claim, and the call returns
/// only once the morph has landed: only then is the price spent. The order
/// being refused is an error.
pub async fn morph_larva<'game>(
    game: Game<'game>,
    treasury: &Treasury,
    larva: Unit<'game>,
    unit_type: UnitType,
    logger: &Logger,
) -> Result<(), BuildError> {
    let name = unit_type.name();
    let _claim = treasury
        .reserve(
            game,
            unit_type.mineral_price(),
            unit_type.supply_required(),
            Priority::Army,
        )
        .await;
    larva.morph(unit_type).map_err(BuildError::Train)?;
    logger.line(game.frame_count(), &format!("{name}: ordered, larva #{}", larva.id()));
    until(game, |_| larva.unit_type() != UnitType::ZERG_LARVA).await;
    Ok(())
}

/// The ling machine: the point is the lings, every larva morphs into a
/// pair while the supply holds. When the supply is capped and the minerals
/// pile up, one larva becomes an overlord instead - it makes room, and the
/// lings continue after it. One overlord in flight at a time. The larvae
/// are morphed explicitly - the hatchery-wide `train` routes same-frame
/// orders to the same first larva - and the ids of the ordered ones are
/// remembered: the morph lands after the latency frame, the fresh larva
/// query would find the same one again.
pub async fn lings<'game>(game: Game<'game>, treasury: Treasury, logger: Rc<Logger>) {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    let mut morphing: Vec<i32> = Vec::new();
    loop {
        let capped = me.supply_used() + 2 > me.supply_total();
        let overlord_pending = own_units(game)
            .any(|unit| unit.unit_type() == UnitType::ZERG_EGG && unit.build_type() == UnitType::ZERG_OVERLORD);
        let unit_type = if !capped {
            UnitType::ZERG_ZERGLING
        } else if overlord_pending || me.minerals() < UnitType::ZERG_OVERLORD.mineral_price() {
            // The overlord egg is in flight, or the minerals are still on
            // their way - wait for one of them.
            next_frame().await;
            continue;
        } else {
            UnitType::ZERG_OVERLORD
        };
        let Some(larva) =
            own_units(game).find(|unit| unit.unit_type() == UnitType::ZERG_LARVA && !morphing.contains(&unit.id()))
        else {
            next_frame().await;
            continue;
        };
        morphing.push(larva.id());
        if morph_larva(game, &treasury, larva, unit_type, &logger).await.is_err() {
            // The order was refused, the larva gets another chance later.
            morphing.retain(|&id| id != larva.id());
            next_frame().await;
        }
    }
}

/// Dumps every own unit as one tab-separated line of the frame: type, id
/// and the current order. Cleared at the match start, one line per frame.
pub fn dump_units(game: Game<'_>, logger: &Logger) {
    let mut line = format!("{:05}", game.frame_count());
    for unit in own_units(game) {
        line.push('\t');
        line.push_str(&format!(
            "{} #{} {}",
            unit.unit_type().name(),
            unit.id(),
            unit.order().name()
        ));
    }
    logger.raw(&line);
}

/// The overlord scout: toward the nearest enemy start location, turn back
/// at the first enemy sighted or once a start location enters sight.
pub async fn scout<'game>(
    game: Game<'game>,
    overlord: Unit<'game>,
    log: Rc<Logger>,
    intel: Intel,
) -> Result<(), TravelError> {
    let home = overlord.position();
    let (target, checked) = sight_point(game, home);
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
    trip_and_report(game, overlord, target, checked, home, &log, "scout", intel).await
}

/// The ground scout: walks to the enemy start location the overlord is not
/// checking, turns back at the first enemy sighted or once a start
/// location enters sight, then returns home.
pub async fn recon<'game>(
    game: Game<'game>,
    drone: Unit<'game>,
    log: Rc<Logger>,
    intel: Intel,
) -> Result<(), TravelError> {
    let home = drone.position();
    let Some(tile) = ground_scout_target(game) else {
        log.line(game.frame_count(), "recon: no second start location to check");
        return Ok(());
    };
    let target = Position::new(tile.x * 32 + 16, tile.y * 32 + 16);
    trip_and_report(game, drone, target, tile, home, &log, "recon", intel).await?;
    // Back from the trip, the drone goes to work: it keeps the patch on
    // its own from the first gather on.
    send_drone_to_mine(game, drone, &mut Vec::new(), &log);
    Ok(())
}

/// The trip out, the report on what was seen and the trip home: shared by
/// the flying and the walking scout. The trip's target location is marked
/// checked in the intel either way.
async fn trip_and_report<'game>(
    game: Game<'game>,
    unit: Unit<'game>,
    target: Position,
    checked: TilePosition,
    home: Position,
    log: &Logger,
    label: &'static str,
    intel: Intel,
) -> Result<(), TravelError> {
    let seen = move_to(game, unit, target, log, label, |game| {
        enemy_in_sight(game, unit).map_or_else(
            || start_location_in_sight(game, unit).map(Seen::Location),
            |enemy| Some(Seen::Enemy(enemy)),
        )
    })
    .await?;
    intel.note_checked(checked);
    match seen {
        Some(Seen::Enemy(enemy)) => {
            let sighted = Enemy { location: enemy.tile_position(), race: enemy.player().race() };
            intel.note_enemy(sighted);
            log.line(
                game.frame_count(),
                &format!(
                    "{label}: enemy sighted at {},{}, race {}",
                    sighted.location.x,
                    sighted.location.y,
                    sighted.race.name()
                ),
            );
        }
        Some(Seen::Location(tile)) => {
            log.line(
                game.frame_count(),
                &format!("{label}: start location {},{} checked, nothing sighted", tile.x, tile.y),
            );
        }
        None => log.line(
            game.frame_count(),
            &format!("{label}: start location checked, nothing sighted"),
        ),
    }
    move_to(game, unit, home, log, label, |_| None::<TilePosition>).await?;
    log.line(game.frame_count(), &format!("{label}: #{} back home", unit.id()));
    Ok(())
}

/// The army driver: one tactic for the whole pack, picked from what the
/// lings have collectively seen. The pack focus-fires one enemy at a
/// time - the nearest fighter when it outnumbers the nearby fighters, the
/// workers when no fighter is near, the buildings once the raid is over.
/// Outnumbered, it groups up at the rally out of the enemy's reach and
/// waits for the pairs to make it a pack. With nothing to bite it sits at
/// the mineral line while the workers may still live, else it marches.
/// The army target is the scouted location, else the deduced one, else
/// the map center - a fresh target re-points everyone, the lings on
/// their way included, and idle lings join the march by themselves.
pub async fn attack<'game>(game: Game<'game>, logger: Rc<Logger>, intel: Intel) {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    let mine = me.start_location();
    let home = Position::new(mine.x * 32 + 16, mine.y * 32 + 16);
    let center = Position::new(game.map_width() * 16, game.map_height() * 16);
    let mut sent_to: Option<Position> = None;
    let mut dispatched: Vec<i32> = Vec::new();
    let mut slowed = false;
    let mut last_tactic = String::new();
    let mut focus: Option<i32> = None;
    let mut sweeping = false;
    let mut sweep_next: usize = 0;
    let mut sweep_order: Option<Vec<Position>> = None;
    loop {
        let target = match intel.enemy() {
            Some(enemy) => Position::new(enemy.location.x * 32 + 16, enemy.location.y * 32 + 16),
            None => match intel.deduced_enemy(mine, &game.start_locations()) {
                Some(tile) => Position::new(tile.x * 32 + 16, tile.y * 32 + 16),
                None => {
                    // Nothing known yet: the pack runs the diagonal,
                    // through the map center toward the farthest start
                    // location no scout has checked. The center is a
                    // pass-through, never a stop.
                    let mut unchecked = intel.unchecked_starts(mine, &game.start_locations());
                    if unchecked.is_empty() {
                        unchecked = game
                            .start_locations()
                            .iter()
                            .copied()
                            .filter(|tile| *tile != mine)
                            .collect();
                    }
                    unchecked
                        .iter()
                        .copied()
                        .max_by_key(|tile| home.distance_squared(Position::new(tile.x * 32 + 16, tile.y * 32 + 16)))
                        .map(|tile| Position::new(tile.x * 32 + 16, tile.y * 32 + 16))
                        .unwrap_or(center)
                }
            },
        };
        let lings: Vec<Unit<'_>> = own_units(game)
            .filter(|unit| unit.unit_type() == UnitType::ZERG_ZERGLING)
            .collect();
        if lings.is_empty() {
            next_frame().await;
            continue;
        }
        if sent_to != Some(target) {
            dispatched.clear();
            for ling in &lings {
                let _ = ling.attack_position(target);
                dispatched.push(ling.id());
            }
            logger.line(
                game.frame_count(),
                &format!("attack: everyone to {},{}", target.x, target.y),
            );
            sent_to = Some(target);
        }
        // What the pack sees decides the frame. Once the pack has run
        // out of things to bite and started sweeping, it keeps sweeping -
        // over the whole map, not one base square - until something
        // found hands control back to the tactics.
        let sight = pack_sight(game, &lings);
        let mut next = tactic(game, &lings, &sight, focus, target);
        next = match next {
            Tactic::March if sweeping => Tactic::Sweep,
            Tactic::Sweep => {
                sweeping = true;
                next
            }
            other => {
                sweeping = false;
                other
            }
        };
        focus = match &next {
            Tactic::Bite(enemy) => Some(enemy.id()),
            _ => None,
        };
        let label = tactic_label(&next);
        if label != last_tactic {
            logger.line(
                game.frame_count(),
                &format!("attack: pack of {} -> {}", lings.len(), label),
            );
            last_tactic = label;
        }
        match next {
            Tactic::Bite(enemy) => {
                for ling in &lings {
                    // Already on the bite: the micro decides whether this
                    // ling darts out of the enemy's swings, otherwise it
                    // stays on the bite.
                    if ling.order_target() == Some(enemy) {
                        if can_command(game, *ling)
                            && let Some(step) = kite_step(*ling, enemy, lings.len())
                        {
                            let _ = ling.move_to(step);
                            logger.line(
                                game.frame_count(),
                                &format!("attack: #{} steps out of the swings", ling.id()),
                            );
                        }
                        continue;
                    }
                    dispatched.retain(|&id| id != ling.id());
                    if !can_command(game, *ling) {
                        continue;
                    }
                    // A fighter gets surrounded first: each ling takes its
                    // own bearing around it, and bites once the ring has
                    // it. Anything else - a worker, a building - is bitten
                    // directly.
                    if is_fighter(&enemy) && ling.distance_to_unit(enemy) > SURROUND_RADIUS {
                        let angle = ling.id() as f64 * GOLDEN_ANGLE;
                        let bearing = Position::new(
                            enemy.position().x + (angle.cos() * f64::from(SURROUND_RADIUS)) as i32,
                            enemy.position().y + (angle.sin() * f64::from(SURROUND_RADIUS)) as i32,
                        );
                        let _ = ling.move_to(bearing);
                    } else {
                        slow_at_first_blood(game, &mut slowed, &logger);
                        let _ = ling.attack_unit(enemy);
                    }
                }
            }
            Tactic::Group => {
                let rally = stride(target, home, RALLY_STANDOFF);
                for ling in &lings {
                    dispatched.retain(|&id| id != ling.id());
                    if can_command(game, *ling) {
                        let _ = ling.move_to(rally);
                    }
                }
            }
            Tactic::Sweep => {
                // One shared worklist for the whole pack: the base grid
                // first, then the map itself, the stops nearest to the
                // enemy base first - the expansions are what the fog
                // still hides, and the near ones first. An idle ling has
                // finished its stop - reached it or given up on it, water
                // and cliffs count too - so it grabs the next one; many
                // lings split the list, none walks it alone.
                if sweep_order.is_none() {
                    let mut stops: Vec<Position> = (0..map_sweep_stops(game))
                        .map(|index| map_waypoint(game, index))
                        .collect();
                    stops.sort_by_key(|stop| stop.distance_squared(target));
                    sweep_order = Some(stops);
                }
                let order = sweep_order.as_ref().expect("unreachable: built just above");
                for ling in &lings {
                    dispatched.retain(|&id| id != ling.id());
                    if !is_idle_now(game, *ling) {
                        continue;
                    }
                    let at = sweep_next;
                    sweep_next += 1;
                    let stop = if at < SWEEP_POINTS {
                        sweep_waypoint(target, at)
                    } else {
                        order[(at - SWEEP_POINTS) % order.len()]
                    };
                    let _ = ling.move_to(stop);
                }
            }
            Tactic::March => {
                // Every idle ling joins or keeps marching: a hatched one
                // on the base and one stalled on the way get the order
                // alike, the throttle bounds the churn.
                for ling in &lings {
                    if can_command(game, *ling) && is_idle_now(game, *ling) {
                        if !dispatched.contains(&ling.id()) {
                            dispatched.push(ling.id());
                            logger.line(
                                game.frame_count(),
                                &format!("attack: #{} joins, to {},{}", ling.id(), target.x, target.y),
                            );
                        }
                        let _ = ling.attack_position(target);
                    }
                }
            }
        }
        next_frame().await;
    }
}

/// The pack's one decision for the frame, every ling follows it.
enum Tactic<'game> {
    /// The whole pack focus-fires this enemy.
    Bite(Unit<'game>),
    /// Outnumbered: group up at the rally and wait for the pairs.
    Group,
    /// Nothing left in sight: walk the ring around the base, together,
    /// and find the rest of it.
    Sweep,
    /// Nothing seen: march to the army target.
    March,
}

/// The pattern the pack runs on: a fighter within the engage reach of
/// any ling decides the fight, and while the pack is many it kills the
/// fighters first - a zealot worth about two lings, a chewed building
/// waits. When the pack cannot win the fight it groups up at the rally
/// and waits for the pairs. No fighter near: every gateway in sight dies
/// before anything else - it falls fast and stops the zealots - then the
/// workers, then the base itself: the resource depot, the pylons, the
/// rest. No standing around: a fleeing worker returns into sight on its
/// own, a chewed building never runs. The pack stays on the enemy it is
/// already biting until that one dies: switching mid-fight splits the
/// bites.
fn tactic<'game>(
    game: Game<'game>,
    lings: &[Unit<'game>],
    sight: &Sight<'game>,
    focus: Option<i32>,
    target: Position,
) -> Tactic<'game> {
    // A fighter at any ling counts: the pack spreads around a base, its
    // center tells nothing about its flanks.
    let engages = |fighter: &Unit<'game>| lings.iter().any(|ling| fighter.distance_to_unit(*ling) <= ENGAGE_REACH);
    let near = sight.fighters.iter().filter(|fighter| engages(fighter)).count();
    if near > 0 {
        let fighter = sight
            .fighters
            .iter()
            .copied()
            .find(|fighter| Some(fighter.id()) == focus && engages(fighter))
            .or_else(|| nearest_to(&sight.fighters, sight.center))
            .expect("unreachable: near counts one");
        // Many lings: the fighters die first, whatever else is around.
        if lings.len() >= GROUP_ODDS * near || production_done(game) {
            return Tactic::Bite(fighter);
        }
        // Too few to win the fight: group up at the rally and wait for
        // the pairs.
        return Tactic::Group;
    }
    // The hypothesis of the match: with the zealots dead, the gateway
    // goes next - no gateway, no new zealots, and the workers can wait.
    // The pack stays on one gateway until it dies: the pack spreads
    // around a base, and a centroid-picked nearest would flip between
    // two gateways forever.
    let gateways: Vec<Unit<'game>> = sight
        .buildings
        .iter()
        .copied()
        .filter(|building| building.unit_type() == UnitType::PROTOSS_GATEWAY)
        .collect();
    let gateway = gateways
        .iter()
        .copied()
        .find(|gateway| Some(gateway.id()) == focus)
        .or_else(|| nearest_to(&gateways, sight.center));
    if let Some(gateway) = gateway {
        return Tactic::Bite(gateway);
    }
    if let Some(worker) = sight
        .workers
        .iter()
        .copied()
        .find(|worker| Some(worker.id()) == focus)
        .or_else(|| nearest_to(&sight.workers, sight.center))
    {
        return Tactic::Bite(worker);
    }
    // With the gateways and the workers gone, the base itself: the
    // resource depot first - it trains the workers - then the pylons -
    // they hold the rest up - then whatever is left. The focus applies
    // here too: one building at a time dies, none flip-flops.
    let sticky = |list: &[Unit<'game>]| {
        list.iter()
            .copied()
            .find(|unit| Some(unit.id()) == focus)
            .or_else(|| nearest_to(list, sight.center))
    };
    let depots: Vec<Unit<'game>> = sight
        .buildings
        .iter()
        .copied()
        .filter(|building| building.unit_type().is_resource_depot())
        .collect();
    if let Some(depot) = sticky(&depots) {
        return Tactic::Bite(depot);
    }
    let pylons: Vec<Unit<'game>> = sight
        .buildings
        .iter()
        .copied()
        .filter(|building| building.unit_type() == UnitType::PROTOSS_PYLON)
        .collect();
    if let Some(pylon) = sticky(&pylons) {
        return Tactic::Bite(pylon);
    }
    if let Some(building) = sticky(&sight.buildings) {
        return Tactic::Bite(building);
    }
    // Nothing to bite anywhere: if the pack is at the base, it sweeps
    // the ring around it together - the fog hides what is left, workers
    // included.
    if sight.center.distance_squared(target) <= SWEEP_REACH * SWEEP_REACH {
        return Tactic::Sweep;
    }
    Tactic::March
}

/// One stop of the pack's zigzag sweep over the enemy base square. The
/// rows run back and forth, so the pack snakes across the base and its
/// sight covers every tile of the square.
fn sweep_waypoint(base: Position, index: usize) -> Position {
    let row = index / SWEEP_COLS;
    let col = index % SWEEP_COLS;
    let col = if row % 2 == 1 { SWEEP_COLS - 1 - col } else { col };
    Position::new(
        base.x - SWEEP_SPAN + (col as i32) * SWEEP_STEP,
        base.y - SWEEP_SPAN + (row as i32) * SWEEP_STEP,
    )
}

/// One stop of the map-wide sweep: rows walk across the whole map and
/// zigzag back, so a pack cycling the stops sees every expansion.
fn map_waypoint(game: Game<'_>, index: usize) -> Position {
    let step = SWEEP_MAP_STEP;
    let cols = ((game.map_width() * 32 + step - 1) / step) as usize;
    let row = index / cols;
    let col = index % cols;
    let col = if row % 2 == 1 { cols - 1 - col } else { col };
    Position::new((col as i32) * step + step / 2, (row as i32) * step + step / 2)
}

/// How many stops the map-wide sweep has: the map square tiled by the
/// sweep stride.
fn map_sweep_stops(game: Game<'_>) -> usize {
    let step = SWEEP_MAP_STEP;
    let cols = ((game.map_width() * 32 + step - 1) / step) as usize;
    let rows = ((game.map_height() * 32 + step - 1) / step) as usize;
    cols * rows
}

/// What the lings have collectively seen this frame: the enemies by kind
/// and the pack's center, the reference point for near and far.
struct Sight<'game> {
    center: Position,
    fighters: Vec<Unit<'game>>,
    workers: Vec<Unit<'game>>,
    buildings: Vec<Unit<'game>>,
}

/// Gathers what any ling sees, each unit once.
fn pack_sight<'game>(game: Game<'game>, lings: &[Unit<'game>]) -> Sight<'game> {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    let mut sight = Sight {
        center: Position::new(
            lings.iter().map(|ling| ling.position().x).sum::<i32>() / lings.len() as i32,
            lings.iter().map(|ling| ling.position().y).sum::<i32>() / lings.len() as i32,
        ),
        fighters: Vec::new(),
        workers: Vec::new(),
        buildings: Vec::new(),
    };
    let mut seen: Vec<i32> = Vec::new();
    for ling in lings {
        for unit in ling.units_in_radius(ling.unit_type().sight_range()) {
            if !unit.exists() || seen.contains(&unit.id()) || unit.player() == me {
                continue;
            }
            seen.push(unit.id());
            if !unit.player().is_enemy(me) {
                // A bystander: critters, mineral fields, neutral units.
            } else if unit.unit_type().is_worker() {
                sight.workers.push(unit);
            } else if unit.unit_type().is_building() {
                sight.buildings.push(unit);
            } else if is_fighter(&unit) {
                sight.fighters.push(unit);
            }
        }
    }
    sight
}

/// The unit of the list nearest to the reference point.
fn nearest_to<'game>(units: &[Unit<'game>], from: Position) -> Option<Unit<'game>> {
    units.iter().copied().min_by_key(|unit| unit.distance_to_position(from))
}

/// One log line per switch: what the pack went for.
fn tactic_label(tactic: &Tactic<'_>) -> String {
    match tactic {
        Tactic::Bite(enemy) => format!("bite {} #{}", enemy.unit_type().name(), enemy.id()),
        Tactic::Group => String::from("group up at the rally"),
        Tactic::Sweep => String::from("sweep the base for the rest"),
        Tactic::March => String::from("march"),
    }
}

/// Sets the game speed once, at the first bite of the match.
fn slow_at_first_blood(game: Game<'_>, slowed: &mut bool, logger: &Logger) {
    if *slowed {
        return;
    }
    *slowed = true;
    game.set_local_speed(ENGAGE_SPEED);
    logger.line(game.frame_count(), "attack: first blood, the game slows down");
}

/// Whether the unit may take a new command: at most one per interval, and
/// none while the previous one is still landing through the latency.
fn can_command(game: Game<'_>, unit: Unit<'_>) -> bool {
    unit.last_command_frame() + game.latency_frames().max(COMMAND_INTERVAL) <= game.frame_count()
}

/// Whether no larva and no egg is left: nothing more will hatch, the held
/// lings are all there is. A gap between two larvae counts as done by
/// mistake, the following push is just early.
fn production_done(game: Game<'_>) -> bool {
    !own_units(game).any(|unit| matches!(unit.unit_type(), UnitType::ZERG_LARVA | UnitType::ZERG_EGG))
}

/// The enemy start location for the ground scout: not ours and not the
/// nearest one, which the overlord is already checking. The nearest of the
/// rest keeps the walk short.
fn ground_scout_target(game: Game<'_>) -> Option<TilePosition> {
    let mine = game
        .self_player()
        .expect("the bot plays a match, not a replay")
        .start_location();
    let home = Position::new(mine.x * 32 + 16, mine.y * 32 + 16);
    let mut others: Vec<TilePosition> = game
        .start_locations()
        .iter()
        .copied()
        .filter(|tile| *tile != mine)
        .collect();
    if others.len() < 2 {
        return None;
    }
    others.sort_by_key(|tile| home.distance_squared(Position::new(tile.x * 32 + 16, tile.y * 32 + 16)));
    Some(others[1])
}

/// What ends the scout's outbound trip: an enemy unit in sight, or an
/// empty enemy start location coming into sight.
enum Seen<'game> {
    Enemy(Unit<'game>),
    Location(TilePosition),
}

/// The first enemy start location within the unit's sight. Our own one is
/// excluded: the overlord spawns inside its sight range.
fn start_location_in_sight<'game>(game: Game<'game>, unit: Unit<'game>) -> Option<TilePosition> {
    // `sight_range` is already in pixels.
    let sight = unit.unit_type().sight_range();
    let mine = game
        .self_player()
        .expect("the bot plays a match, not a replay")
        .start_location();
    game.start_locations()
        .iter()
        .copied()
        .filter(|tile| *tile != mine)
        .find(|tile| {
            unit.position()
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
    label: &'static str,
    mut watch: impl FnMut(Game<'game>) -> Option<T>,
) -> Result<Option<T>, TravelError> {
    let id = unit.id();
    // A freshly hatched unit spends a few frames in a birth order and
    // refuses the move, so the order waits for the unit to become mobile.
    until(game, |_| unit.can_move()).await;
    unit.move_to(target).map_err(TravelError::Order)?;
    log.line(
        game.frame_count(),
        &format!("{label}: #{id} goes to {},{}", target.x, target.y),
    );
    until(game, |game| {
        !unit.exists() || is_idle_now(game, unit) || watch(game).is_some()
    })
    .await;
    if !unit.exists() {
        return Err(TravelError::Lost(id));
    }
    Ok(watch(game))
}

/// Why a trip stops: the move order was refused or the unit died mid-trip.
pub enum TravelError {
    Order(Error),
    Lost(i32),
}

impl fmt::Display for TravelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TravelError::Order(error) => write!(f, "move failed: {error}"),
            TravelError::Lost(id) => write!(f, "unit #{id} lost"),
        }
    }
}

/// Why building a structure fails: no drone to build with, no place by the
/// start location, the order refused, the drone lost or the order dead on
/// the way, a train order refused.
pub enum BuildError {
    NoDrone,
    NoPlace,
    Order(Error),
    Lost(i32),
    OrderDied(i32),
    Train(Error),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::NoDrone => write!(f, "no drone to build with"),
            BuildError::NoPlace => write!(f, "no place for the building near the start location"),
            BuildError::Order(error) => write!(f, "build order failed: {error}"),
            BuildError::Lost(id) => write!(f, "builder #{id} lost"),
            BuildError::OrderDied(id) => write!(f, "builder #{id} idle again, order died"),
            BuildError::Train(error) => write!(f, "train failed: {error}"),
        }
    }
}

/// Waits for an own unit of the type and hands it over.
pub async fn wait_for<'game>(game: Game<'game>, unit_type: UnitType) -> Unit<'game> {
    until(game, |game| own_unit(game, unit_type).is_some()).await;
    own_unit(game, unit_type).expect("unreachable: the same-frame query just found this unit")
}

/// Builds a structure a drone morphs into, near the start location: claims
/// the price in the treasury, picks a drone, sends it to the place, returns
/// the building once the morph has started (only then are the minerals
/// spent, so the claim lives until there). A building has the lowest
/// spending priority: the army and the workers order first. Every failure
/// is an error, see `BuildError`.
pub async fn wait_then_morph<'game>(
    game: Game<'game>,
    unit_type: UnitType,
    treasury: &Treasury,
    logger: &Logger,
) -> Result<Unit<'game>, BuildError> {
    let name = unit_type.name();
    let me = game.self_player().expect("the bot plays a match, not a replay");

    // The claim on the price.
    let _claim = treasury
        .reserve(
            game,
            unit_type.mineral_price(),
            unit_type.supply_required(),
            Priority::Build,
        )
        .await;

    // The drone.
    let builder = pick_builder(game).ok_or(BuildError::NoDrone)?;

    // The trip and the morph.
    let start = me.start_location();
    let tile = game.build_location_with(unit_type, start, 64, unit_type.requires_creep());
    if !game.can_build_here_with(tile, unit_type, Some(builder), false) {
        return Err(BuildError::NoPlace);
    }
    let frame = game.frame_count();
    builder.build(unit_type, tile).map_err(BuildError::Order)?;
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
    until(game, |game| {
        !builder.exists() || builder.unit_type() == unit_type || is_free(game, builder)
    })
    .await;
    if !builder.exists() {
        return Err(BuildError::Lost(builder.id()));
    }
    if builder.unit_type() != unit_type {
        // Idle again with no fresh order: the order died on the way.
        return Err(BuildError::OrderDied(builder.id()));
    }
    logger.line(game.frame_count(), &format!("{name}: started"));
    Ok(builder)
}

/// Whether an own larva exists: the depot train routes to one, and without
/// one the order is refused with `Unit_Does_Not_Exist`.
fn has_larva(game: Game<'_>) -> bool {
    own_units(game).any(|unit| unit.unit_type() == UnitType::ZERG_LARVA)
}

/// Waits for the treasury claim, a larva, then orders the depot to train
/// one unit of the type. The claim has worker priority: the army morphs
/// first when the minerals do not go around, so a worker waits for its
/// supply while the lings take theirs. Returns once the egg is visible,
/// the price is spent by then: a stream of orders can occupy every larva
/// without waiting for the hatches. The order being refused is an error.
pub async fn train_egg<'game>(
    game: Game<'game>,
    depot: Unit<'game>,
    unit_type: UnitType,
    treasury: &Treasury,
    logger: &Logger,
) -> Result<(), BuildError> {
    let name = unit_type.name();
    let _claim = treasury
        .reserve(
            game,
            unit_type.mineral_price(),
            unit_type.supply_required(),
            Priority::Worker,
        )
        .await;
    until(game, |_| has_larva(game)).await;
    depot.train(unit_type).map_err(BuildError::Train)?;
    logger.line(game.frame_count(), &format!("{name}: ordered"));
    until(game, |game| {
        own_units(game).any(|unit| unit.unit_type() == UnitType::ZERG_EGG && unit.build_type() == unit_type)
    })
    .await;
    Ok(())
}

/// Orders the egg through `train_egg` and waits for the hatch. The morph
/// keeps the unit's identity: the egg carries the larva's id and the
/// hatched unit carries the egg's id, so the newborn is found by the egg's
/// id - not by a handle, not by a set diff.
pub async fn train<'game>(
    game: Game<'game>,
    depot: Unit<'game>,
    unit_type: UnitType,
    treasury: &Treasury,
    logger: &Logger,
) -> Result<Unit<'game>, BuildError> {
    let name = unit_type.name();
    train_egg(game, depot, unit_type, treasury, logger).await?;
    // The order lands after the latency frame, then the egg follows the
    // order.
    until(game, |game| {
        own_units(game).any(|unit| unit.unit_type() == UnitType::ZERG_EGG && unit.build_type() == unit_type)
    })
    .await;
    let egg_id = own_units(game)
        .find(|unit| unit.unit_type() == UnitType::ZERG_EGG && unit.build_type() == unit_type)
        .expect("unreachable: the same-frame query just found this egg")
        .id();
    until(game, |game| {
        own_units(game).any(|unit| unit.id() == egg_id && unit.unit_type() == unit_type)
    })
    .await;
    let newborn = own_units(game)
        .find(|unit| unit.id() == egg_id && unit.unit_type() == unit_type)
        .expect("unreachable: the same-frame query just found this unit");
    logger.line(game.frame_count(), &format!("{name}: hatched, unit #{}", newborn.id()));
    Ok(newborn)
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

/// The first own unit of the type, a building under construction included.
fn own_unit<'game>(game: Game<'game>, unit_type: UnitType) -> Option<Unit<'game>> {
    own_units(game).find(|unit| unit.unit_type() == unit_type)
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
fn sight_point(game: Game<'_>, from: Position) -> (Position, TilePosition) {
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
        let tile = TilePosition::new(nearest.x / 32, nearest.y / 32);
        return (nearest, tile);
    }
    let k = f64::from(sight) / dist;
    let point = Position::new(nearest.x + (dx * k) as i32, nearest.y + (dy * k) as i32);
    let tile = TilePosition::new(nearest.x / 32, nearest.y / 32);
    (point, tile)
}

/// The first enemy unit or building in the unit's sight.
fn enemy_in_sight<'game>(game: Game<'game>, unit: Unit<'game>) -> Option<Unit<'game>> {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    unit.units_in_radius(unit.unit_type().sight_range())
        .find(|unit| unit.exists() && unit.player().is_enemy(me))
}

/// The own units that exist.
pub fn own_units<'game>(game: Game<'game>) -> impl Iterator<Item = Unit<'game>> + 'game {
    let me = game.self_player().expect("the bot plays a match, not a replay");
    all_units(game).filter(move |unit| unit.exists() && unit.player() == me)
}

pub fn own_drones<'game>(game: Game<'game>) -> impl Iterator<Item = Unit<'game>> + 'game {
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
