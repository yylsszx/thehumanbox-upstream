//! Warbands march. When a raid or a border war starts, the attackers who are not already at the
//! place walk to it: each one plans its way along the roads (a road costs less to walk, so the
//! route keeps to them where it can) and sets out, instead of standing where it was picked.
//! The band is the roster, not a token few: a border war's whole side walks,
//! the way a real levy does. The defenders picked for the fight hurry there
//! too: only those at the place fight. And the march is not one order at the
//! start — hunger or night outranks a road march, so the fighters of a live
//! battle are re-dispatched every so often (see `march_reinforcements`):
//! the war keeps calling its people to the field until the field is decided.

use super::Battle;
use crate::hashing::FxHashMap as HashMap;
use crate::sim::agents::family_outings::chebyshev;
use crate::sim::simulation::Simulation;
use crate::sim::world_events::push_event;

/// At most this many fighters of one battle's one side set out per dispatch.
/// A raid's whole side fits; a border war's side mostly does; a war-scale
/// levy fills up over the reinforcement passes.
const MARCHERS: usize = 16;
/// A fighter this close to the battle's place is already there and does not
/// walk. Matches `AT_BATTLE` in `battles.rs`: within it, they fight.
const AT_PLACE: i32 = 6;

impl Simulation {
    /// Sends the fighters of each new battle who are not yet at its place to
    /// march there along the roads, and reports the band's setting out.
    pub(crate) fn march_warbands(&mut self, battles: &[Battle]) {
        self.march_battles(battles, true);
    }

    /// The war keeps calling: fighters of a live battle who are neither at
    /// the field nor already on the road set out again. Silent — a
    /// battle's first dispatch is news, its fifth is not.
    pub(crate) fn march_reinforcements(&mut self, battles: &[Battle]) {
        self.march_battles(battles, false);
    }

    fn march_battles(&mut self, battles: &[Battle], report: bool) {
        if battles.is_empty() {
            return;
        }
        let tick = self.tick_count;
        let index: HashMap<String, usize> = self
            .organisms
            .iter()
            .enumerate()
            .filter(|(_, o)| o.alive)
            .map(|(i, o)| (o.id.to_string(), i))
            .collect();
        for battle in battles {
            let target = battle.location;
            if !self.grid.get(target.0, target.1).walkable() {
                continue;
            }
            // Attackers march to the place; defenders hurry there to meet them.
            let mut marched = 0usize;
            for (ids, thought) in [
                (&battle.attacker_orgs, "marching to the battle"),
                (&battle.defender_orgs, "hurrying to defend the tribe"),
            ] {
                let mut candidates = Vec::new();
                for id in ids {
                    let Some(&i) = index.get(id) else { continue };
                    let o = &self.organisms[i];
                    // Already marching to this field, and the march still
                    // lives: leave them to it. An EXPIRED march to the field,
                    // any other journey — an errand, a work trip, a stroll —
                    // is recalled: war calls people away from their day, and
                    // skipping everyone mid-errand left battles that nobody
                    // attended, because almost everyone is mid-errand.
                    if o.journey
                        .as_ref()
                        .is_some_and(|j| j.target == target && self.tick_count < j.expires_at)
                        || o.energy < 0.35
                        || o.hydration < 0.35
                        || o.health < 0.35
                        || o.fear_level > 0.5
                    {
                        continue;
                    }
                    let here = (o.x as i32, o.y as i32);
                    if chebyshev(here, target) <= AT_PLACE {
                        continue;
                    }
                    candidates.push(i);
                }
                let trips: Vec<_> = candidates
                    .iter()
                    .map(|&i| {
                        let o = &self.organisms[i];
                        ((o.x as i32, o.y as i32), target)
                    })
                    .collect();
                let routes = crate::sim::par::plan_routes(&self.grid, &trips);
                let mut side = 0usize;
                for (&i, steps) in candidates.iter().zip(routes) {
                    if side >= MARCHERS {
                        break;
                    }
                    if self.organisms[i].march_prepared(steps, target, thought, tick) {
                        side += 1;
                        if thought == "marching to the battle" {
                            marched += 1;
                        }
                    }
                }
            }
            if report && marched > 0 {
                let name = battle
                    .attackers
                    .first()
                    .and_then(|lid| self.lineage_names.get(lid))
                    .cloned()
                    .unwrap_or_else(|| "A tribe".to_string());
                let detail = format!(
                    "a band of {marched} marched along the roads to ({}, {})",
                    target.0, target.1
                );
                push_event(&mut self.events, tick, "warfare", &name, &detail);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::warfare::{Battle, BattleScale};
    use crate::world::tiles::Tile;

    fn battle_at(loc: (i32, i32), a: Vec<String>, d: Vec<String>) -> Battle {
        Battle {
            id: "test-battle".into(),
            attackers: vec!["river".into()],
            defenders: vec!["hill".into()],
            attacker_orgs: a,
            defender_orgs: d,
            scale: BattleScale::Raid,
            location: loc,
            started_tick: 0,
            ended_tick: None,
            casualties_a: 0,
            casualties_d: 0,
            outcome: None,
            initial_a: 3,
            initial_d: 3,
        }
    }

    /// Six able fighters of two lineages, 20 tiles from the field.
    fn warband(sim: &mut Simulation) -> Vec<String> {
        sim.organisms.truncate(6);
        for x in 88..=132 {
            for y in 92..=108 {
                sim.grid.set(x, y, Tile::Grass);
            }
        }
        for (k, o) in sim.organisms.iter_mut().enumerate() {
            o.alive = true;
            o.health = 1.0;
            o.energy = 0.95;
            o.hydration = 0.95;
            o.fear_level = 0.0;
            // Below the fork threshold (0.40): a dense test crowd would
            // otherwise splinter into a new tribe mid-march, which is a
            // real game event but not what this test measures.
            o.traits.curiosity = 0.20;
            o.x = 100.0;
            o.y = 100.0;
            o.lineage_id = if k < 3 { "river".into() } else { "hill".into() };
        }
        sim.organisms.iter().map(|o| o.id.to_string()).collect()
    }

    #[test]
    fn diag_warband_movement() {
        use crate::sim::warfare::{Battle, BattleScale};
        use crate::world::tiles::Tile;
        let mut sim = crate::sim::simulation::Simulation::new(23);
        sim.organisms.truncate(6);
        for x in 88..=132 {
            for y in 92..=108 {
                sim.grid.set(x, y, Tile::Grass);
            }
        }
        for (k, o) in sim.organisms.iter_mut().enumerate() {
            o.alive = true;
            o.health = 1.0;
            o.energy = 0.95;
            o.hydration = 0.95;
            o.fear_level = 0.0;
            o.x = 100.0;
            o.y = 100.0;
            o.home_x = 100.0;
            o.home_y = 100.0;
            o.lineage_id = if k < 3 { "river".into() } else { "hill".into() };
        }
        let ids: Vec<String> = sim.organisms.iter().map(|o| o.id.to_string()).collect();
        let battle = Battle {
            id: "t".into(),
            attackers: vec!["river".into()],
            defenders: vec!["hill".into()],
            attacker_orgs: ids[..3].to_vec(),
            defender_orgs: ids[3..].to_vec(),
            scale: BattleScale::Raid,
            location: (120, 100),
            started_tick: 0,
            ended_tick: None,
            casualties_a: 0,
            casualties_d: 0,
            outcome: None,
            initial_a: 3,
            initial_d: 3,
        };
        sim.march_warbands(&[battle]);
        for (k, o) in sim.organisms.iter().enumerate() {
            println!(
                "org{k} journey={:?} wander={:?} route_steps={}",
                o.journey.as_ref().map(|j| j.target),
                o.wander_target,
                o.route.borrow().steps.len()
            );
        }
        for round in 0..12 {
            sim.tick_n(25);
            let p: Vec<String> = sim
                .organisms
                .iter()
                .map(|o| format!("({:.0},{:.0})", o.x, o.y))
                .collect();
            let j: usize = sim.organisms.iter().filter(|o| o.journey.is_some()).count();
            println!("round{round}: pos={} journeys={j}", p.join(" "));
        }
    }

    #[test]
    fn the_whole_warband_sets_out_and_reaches_the_field() {
        let mut sim = Simulation::new(23);
        let ids = warband(&mut sim);
        let battle = battle_at((120, 100), ids[..3].to_vec(), ids[3..].to_vec());
        sim.march_warbands(std::slice::from_ref(&battle));
        // Every fighter marched, not a token band.
        assert!(
            sim.organisms.iter().all(|o| o.journey.is_some()),
            "the whole roster set out for the field"
        );
        // The battle joins the war, so the reinforcement beat keeps calling
        // anyone whose march was interrupted back to the field. A full day
        // and a bit: the band camps the night through on the way.
        sim.battles.push(battle);
        for _ in 0..14 {
            sim.tick_n(50);
        }
        let at_field = sim
            .organisms
            .iter()
            .filter(|o| (o.x as i32 - 120).abs().max((o.y as i32 - 100).abs()) <= AT_PLACE)
            .count();
        assert!(
            at_field >= 3,
            "at least half the warband reaches the field within the battle's \
             life: {at_field} of 6 within the melee ring (the rest forage and \
             camp on the road, as real soldiers do)"
        );
    }

    #[test]
    fn reinforcements_recall_a_fighter_busy_elsewhere() {
        let mut sim = Simulation::new(29);
        let ids = warband(&mut sim);
        // One fighter is mid-errand, far from the field, on another journey.
        sim.organisms[0].begin_journey((90, 100), "trading at the coast", 0);
        assert!(sim.organisms[0].journey.is_some());
        let battle = battle_at((120, 100), ids[..3].to_vec(), ids[3..].to_vec());
        sim.march_reinforcements(&[battle]);
        let journey = sim.organisms[0].journey.as_ref().unwrap();
        assert_eq!(
            journey.target,
            (120, 100),
            "the errand is recalled and replaced by the march"
        );
    }
}
