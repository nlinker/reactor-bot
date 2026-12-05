//! What the bot knows about the enemy: written by the scouts, read by anyone.
//! A match's global state, shared between the bot and its tasks.

use std::{cell::RefCell, collections::HashSet, rc::Rc};

use bwapi::{Race, TilePosition};

/// The enemy as scouted: where it was seen and what race it plays.
#[derive(Clone, Copy)]
pub struct Enemy {
    pub location: TilePosition,
    pub race: Race,
}

/// The enemy scouted so far and the enemy start locations the scouts
/// checked and found empty.
#[derive(Default)]
struct Knowledge {
    enemy: Option<Enemy>,
    checked: HashSet<TilePosition>,
}

/// The knowledge about the enemy. The bot holds one, the tasks get clones.
#[derive(Clone, Default)]
pub struct Intel(Rc<RefCell<Knowledge>>);

impl Intel {
    /// The enemy scouted so far, if any.
    pub fn enemy(&self) -> Option<Enemy> {
        self.0.borrow().enemy
    }

    /// Records where the enemy was seen and its race.
    pub fn note_enemy(&self, enemy: Enemy) {
        self.0.borrow_mut().enemy = Some(enemy);
    }

    /// Marks an enemy start location as checked: the scout reached it and
    /// found nothing there.
    pub fn note_checked(&self, tile: TilePosition) {
        self.0.borrow_mut().checked.insert(tile);
    }

    /// The enemy start location deduced from the unchecked ones: when only
    /// one is left unchecked, the enemy is there.
    pub fn deduced_enemy(&self, mine: TilePosition, all: &[TilePosition]) -> Option<TilePosition> {
        let checked = &self.0.borrow().checked;
        let unchecked: Vec<TilePosition> = all
            .iter()
            .copied()
            .filter(|tile| *tile != mine && !checked.contains(tile))
            .collect();
        if unchecked.len() == 1 { Some(unchecked[0]) } else { None }
    }

    /// The start locations no scout has checked yet: not ours, not marked
    /// checked.
    pub fn unchecked_starts(&self, mine: TilePosition, all: &[TilePosition]) -> Vec<TilePosition> {
        let checked = &self.0.borrow().checked;
        all.iter()
            .copied()
            .filter(|tile| *tile != mine && !checked.contains(tile))
            .collect()
    }
}
