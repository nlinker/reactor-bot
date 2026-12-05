//! The melee micro: the small moves of a ling inside a fight. The
//! kiting spreads the enemy's swings over the pack instead of letting
//! them pile up on one ling.

use bwapi::{Position, Unit, UnitType};

/// The kiting step: how far the bitten ling darts out before coming
/// back to the bite (pixels).
const KITE_STRIDE: i32 = 3 * 32;

/// A ground fighter: no workers, no buildings, no flyers, no larvae or
/// eggs.
pub fn is_fighter(unit: &Unit<'_>) -> bool {
    let unit_type = unit.unit_type();
    !unit_type.is_worker()
        && !unit_type.is_building()
        && !unit_type.is_flyer()
        && unit_type != UnitType::ZERG_LARVA
        && unit_type != UnitType::ZERG_EGG
}

/// One stride from `from` toward `to`, landing on `to` when it is nearer
/// than the stride itself.
pub fn stride(from: Position, to: Position, step: i32) -> Position {
    let dx = f64::from(to.x - from.x);
    let dy = f64::from(to.y - from.y);
    let dist = dx.hypot(dy);
    if dist <= f64::from(step) {
        return to;
    }
    let k = f64::from(step) / dist;
    Position::new(from.x + (dx * k) as i32, from.y + (dy * k) as i32)
}

/// Whether the bitten ling darts out of the enemy's swings now, and
/// where. The ling under a fighter's swings steps aside and comes back
/// to the bite - the enemy re-targets a neighbor, and instead of one
/// dying ling there are two half-health ones. A lone ling gains nothing:
/// it dies whatever it does, so it keeps biting and deals all the damage
/// it can. `None` to keep biting.
pub fn kite_step<'game>(ling: Unit<'game>, enemy: Unit<'game>, pack: usize) -> Option<Position> {
    if !is_fighter(&enemy) || pack <= 1 || enemy.order_target() != Some(ling) {
        return None;
    }
    let from = ling.position();
    let foe = enemy.position();
    let away = Position::new(2 * from.x - foe.x, 2 * from.y - foe.y);
    Some(stride(from, away, KITE_STRIDE))
}
