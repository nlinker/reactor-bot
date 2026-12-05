//! The treasury: every task that spends minerals or supply claims them
//! here first, so two tasks cannot spend the same minerals. A claim lives
//! until the order has landed and the price is truly spent - the game
//! deducts it only after the latency frames.

use std::{cell::RefCell, rc::Rc};

use bwapi::Game;

use crate::reactor::until;

/// The spending order: the army first, then the workers, then the
/// buildings. A request waits for the claims of its own priority and
/// above, the lower ones wait for it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Build,
    Worker,
    Army,
}

/// One held claim.
struct Request {
    id: u64,
    priority: Priority,
    minerals: i32,
    supply: i32,
}

#[derive(Default)]
struct Ledger {
    next_id: u64,
    held: Vec<Request>,
}

/// The shared ledger of what is being spent. One per match, clones share it.
#[derive(Clone, Default)]
pub struct Treasury(Rc<RefCell<Ledger>>);

/// A claim on minerals and supply, released by dropping it - in the
/// success and the error path alike.
pub struct Reservation {
    treasury: Treasury,
    id: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.treasury
            .0
            .borrow_mut()
            .held
            .retain(|request| request.id != self.id);
    }
}

impl Treasury {
    /// Waits until the minerals and the supply room are there for this
    /// priority, then holds them for the caller.
    pub async fn reserve<'game>(
        &self,
        game: Game<'game>,
        minerals: i32,
        supply: i32,
        priority: Priority,
    ) -> Reservation {
        let id = {
            let mut ledger = self.0.borrow_mut();
            let id = ledger.next_id;
            ledger.next_id += 1;
            ledger.held.push(Request { id, priority, minerals, supply });
            id
        };
        until(game, |_| self.granted(game, id, minerals, supply, priority)).await;
        Reservation { treasury: self.clone(), id }
    }

    /// Whether the request may spend now: the unspent minerals and the
    /// free supply cover the price plus what the claims of the same and
    /// the higher priority hold.
    fn granted(&self, game: Game<'_>, id: u64, minerals: i32, supply: i32, priority: Priority) -> bool {
        let me = game.self_player().expect("the bot plays a match, not a replay");
        let ledger = self.0.borrow();
        let (held_minerals, held_supply) = ledger
            .held
            .iter()
            .filter(|request| request.id != id && request.priority >= priority)
            .fold((0, 0), |(minerals, supply), request| {
                (minerals + request.minerals, supply + request.supply)
            });
        me.minerals() - held_minerals >= minerals && me.supply_total() - me.supply_used() - held_supply >= supply
    }
}
