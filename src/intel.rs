//! What the bot knows about the enemy: written by the scouts, read by anyone.
//! A match's global state, shared between the bot and its tasks.

use std::{cell::RefCell, rc::Rc};

use bwapi::{Race, TilePosition};

/// The enemy as scouted: where it was seen and what race it plays.
#[derive(Clone, Copy)]
pub struct Enemy {
    pub location: TilePosition,
    pub race: Race,
}

/// The knowledge about the enemy. The bot holds one, the tasks get clones.
#[derive(Clone, Default)]
pub struct Intel(Rc<RefCell<Option<Enemy>>>);

impl Intel {
    /// The enemy scouted so far, if any.
    pub fn enemy(&self) -> Option<Enemy> {
        *self.0.borrow()
    }

    /// Records where the enemy was seen and its race.
    pub fn note_enemy(&self, enemy: Enemy) {
        *self.0.borrow_mut() = Some(enemy);
    }
}
