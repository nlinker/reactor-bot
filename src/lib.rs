mod intel;
mod log;
mod micro;
mod reactor;
mod strategy;
mod tasks;
mod treasury;

use std::rc::Rc;

use bwapi::{Bot, Color, Context, CoordinateType, TextColor, UnitSet};
use intel::Intel;
use log::Logger;
use reactor::Reactor;
use tasks::heartbeat;

/// Game speed from the first frame on: fastest, the fight slows it down
/// once the lings draw first blood.
const LOCAL_SPEED_START: i32 = 0;

/// Game speed once the lings engage: one notch below the start speed,
/// set once at the first bite so the fight is readable.
const ENGAGE_SPEED: i32 = 1;

/// The bot of one match: the tasks and what they share.
pub struct ReactorBot<'game> {
    name: String,
    /// Live set descriptor: valid for the whole match, read through a `Context`.
    own_units: UnitSet<'game>,
    /// Decision-point log, truncated at match start. Shared with the tasks.
    logger: Rc<Logger>,
    /// Per-frame dump of every own unit: type, id, order.
    units_log: Rc<Logger>,
    /// What the scouts learned about the enemy. Shared with the tasks.
    intel: Intel,
    /// The async tasks, polled once per frame.
    reactor: Reactor<'game>,
}

impl<'game> ReactorBot<'game> {
    /// Overlay: frame, units, resources.
    fn draw_stats(&self, cx: Context<'_, 'game>) {
        let game = cx.game();
        let message = format!(
            "{}build: {}, frame: {}{}, own units {}",
            TextColor::Green,
            env!("BUILD_LOCAL_TIME"),
            game.frame_count(),
            TextColor::Default,
            self.own_units.len(cx),
        );
        game.draw_text(CoordinateType::Screen, 10, 10, &message);
        game.draw_line(CoordinateType::Screen, 10, 21, 40, 21, Color::RED);

        // BWAPI counts supply in halves.
        let me = game.self_player().expect("the bot plays a match, not a replay");
        let supply = format!(
            "U {}/{}, m {} g {}",
            me.supply_used() / 2,
            me.supply_total() / 2,
            me.minerals(),
            me.gas(),
        );
        game.draw_text(CoordinateType::Screen, 10, 26, &supply);

        let enemy = match self.intel.enemy() {
            Some(enemy) => format!(
                "enemy {} at {},{}",
                enemy.race.name(),
                enemy.location.x,
                enemy.location.y
            ),
            None => String::from("enemy: not scouted"),
        };
        game.draw_text(CoordinateType::Screen, 10, 34, &enemy);
    }
}

impl<'game> Bot<'game> for ReactorBot<'game> {
    fn on_start(cx: Context<'_, 'game>) -> Self {
        let game = cx.game();
        let name = String::from("Reactor-bot");
        game.send_text(&format!("Hello from Rust! {name} reporting in"));

        // Fast-forward, single player only.
        game.set_local_speed(LOCAL_SPEED_START);
        // No command deduplication: the logs must show every order as
        // issued, the tasks throttle themselves instead.
        game.set_command_optimization_level(0);

        let me = game.self_player().expect("the bot plays a match, not a replay");
        let logger = Rc::new(Logger::open());
        let units_log = Rc::new(Logger::open_named(&format!("{}-units.log", env!("CARGO_PKG_NAME"))));
        logger.line(
            game.frame_count(),
            &format!(
                "start: build {}, map {}, seed {}",
                env!("BUILD_UNIX_TIME"),
                game.map_name(),
                game.random_seed()
            ),
        );

        let reactor = Reactor::new();
        let spawner = reactor.spawner();
        let intel = Intel::default();
        spawner.spawn(heartbeat(game, logger.clone()));
        // A failed build order step ends the strategy, the error goes to the log.
        spawner.spawn_with_log(
            game,
            logger.clone(),
            "strategy",
            strategy::strategy(game, logger.clone(), spawner.clone(), intel.clone()),
        );

        ReactorBot { name, own_units: me.units(), logger, units_log, intel, reactor }
    }

    fn on_end(self, cx: Context<'_, 'game>, is_winner: bool) {
        let game = cx.game();
        let result = if is_winner { "won" } else { "lost" };
        self.logger.line(
            game.frame_count(),
            &format!("end: {result}, own units {}", self.own_units.len(cx)),
        );
        game.send_text(&format!("{} {result} at frame {}", self.name, game.frame_count()));
    }

    fn on_frame(&mut self, cx: Context<'_, 'game>) {
        self.draw_stats(cx);
        tasks::dump_units(cx.game(), &self.units_log);
        self.reactor.tick();
    }
}

bwapi::bot!(ReactorBot);
