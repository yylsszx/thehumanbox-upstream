use super::*;

/// How often territory is re-validated against the living (see
/// [`Simulation::normalize_territory`]): settlement reach asserted, anchorless
/// tiles decayed, the dead's land released. The offset phase `311` keeps it
/// off the other 600-tick beats.
pub(crate) const TERRITORY_STEP: u64 = 600;
pub(crate) const TERRITORY_PHASE: u64 = 311;

/// How a claim may treat land another lineage already holds.
///
/// `Passive` claims — the ones that run on their own every day, homes
/// stamping the ground they live on and settlements asserting their reach —
/// only take land nobody holds: two neighbouring villages each re-stamping
/// every 40 ticks used to flip the shared tiles' owner twice per cycle,
/// flicker the borders and grow the permanent "contested" overlap, so the
/// daily claims no longer steal. `Assertive` claims — a deliberate act by an
/// organism (`claim_land`, `establish_borders`) or a conquest — take held
/// land and evict the previous holder from the set, so a seizure is a real
/// transfer, not a second, ghost entry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claim {
    Passive,
    Assertive,
}

impl Simulation {
    pub(super) fn tick_settlements(&mut self) {
        crate::sim::civ::settlements::tick(self);
    }

    /// Claim all non-water tiles within `radius` of `(cx, cy)` for lineage `lid`.
    /// Caps each lineage at 400 tiles - evicts tiles farthest from the
    /// lineage's own centre (its living members' centroid, from the
    /// per-tick lineage aggregates), so the shape a cap eviction leaves
    /// holds still instead of rotating with whichever home stamped last.
    pub(crate) fn claim_territory(&mut self, lid: &str, cx: i32, cy: i32, radius: i32) {
        self.claim_territory_with(lid, cx, cy, radius, Claim::Passive);
    }

    pub(crate) fn claim_territory_with(&mut self, lid: &str, cx: i32, cy: i32, radius: i32, claim: Claim) {
        // The cap is the settlement ladder, not a flat number: a polity's
        // border grows with what it actually is (see `settlements.rs` for
        // the tiers). A fixed 400 clipped every grown tribe the moment its
        // buildings entered the claim, evicting exactly the far discs the
        // border was drawn to include.
        let max_territory = 400 + 200 * usize::from(self.settlement_tiers.get(lid).copied().unwrap_or(0));
        // A stable eviction centre: the lineage's living centroid, not the
        // claim's own centre (that churned the shape on every stamp).
        let lineage_centre = self
            .lineage_aggregates
            .get(lid)
            .copied()
            .map(LineageAggregate::center)
            .unwrap_or((cx, cy));
        // Pre-compute the tile list so we can update both maps without
        // holding two mutable borrows on `self` simultaneously.
        let mut to_claim: Vec<(i32, i32)> = Vec::new();
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy > radius * radius {
                    continue;
                }
                let tx = (cx + dx).clamp(0, crate::world::grid::WIDTH as i32 - 1);
                let ty = (cy + dy).clamp(0, crate::world::grid::HEIGHT as i32 - 1);
                if matches!(self.grid.get(tx, ty), Tile::Water | Tile::Void) {
                    continue;
                }
                // A passive claim leaves held land alone: the flicker of
                // two neighbours re-stamping each other's tiles is exactly
                // what this check removes.
                if claim == Claim::Passive
                    && self
                        .tile_owner
                        .get(&(tx, ty))
                        .is_some_and(|owner| owner.as_str() != lid)
                {
                    continue;
                }
                to_claim.push((tx, ty));
            }
        }
        if !self.territory.contains_key(lid) {
            self.territory.insert(lid.to_string().into(), Default::default());
        }
        let mut stolen_from: Vec<(crate::intern::Sym, (i32, i32))> = Vec::new();
        if claim == Claim::Assertive {
            for &p in &to_claim {
                if let Some(owner) = self.tile_owner.get(&p) {
                    if owner.as_str() != lid {
                        stolen_from.push((*owner, p));
                    }
                }
            }
        }
        let Some(tiles) = self.territory.get_mut(lid) else {
            return;
        };
        for p in &to_claim {
            tiles.insert(*p);
        }
        let mut evicted: Vec<(i32, i32)> = Vec::new();
        if tiles.len() > max_territory {
            // The tiles farthest from the lineage's centre go. Ties at the same
            // distance are broken by coordinates, never by the order the set
            // yields them: that order is random per set, so using it would let
            // the same world evict different tiles from run to run.
            let (ex, ey) = lineage_centre;
            let mut ranked: Vec<(i32, i32, i32)> = tiles
                .iter()
                .map(|&(x, y)| (-((x - ex) * (x - ex) + (y - ey) * (y - ey)), x, y))
                .collect();
            // Only the `excess` farthest are wanted: pick them out rather than sorting all.
            let excess = ranked.len() - max_territory;
            ranked.select_nth_unstable(excess);
            ranked.truncate(excess);
            for (_, x, y) in ranked {
                tiles.swap_remove(&(x, y));
                evicted.push((x, y));
            }
        }
        // A seizure is a transfer: the tiles leave the previous holder's set
        // too, not only the inverse map. Accumulated double entries were the
        // "contested everywhere" the map used to pulse with.
        for (holder, p) in stolen_from {
            if let Some(holder_tiles) = self.territory.get_mut(&holder) {
                holder_tiles.swap_remove(&p);
            }
        }
        // Update the inverse map: held or unheld, the claim's tiles are now
        // this lineage's. Evictions only clear the inverse entry if it was
        // owned by *this* lineage.
        for p in to_claim {
            match self.tile_owner.get_mut(&p) {
                Some(owner) if owner.as_str() == lid => {}
                Some(owner) => {
                    *owner = lid.into();
                }
                None => {
                    self.tile_owner.insert(p, lid.into());
                }
            }
        }
        for p in evicted {
            if let Some(owner) = self.tile_owner.get(&p) {
                if owner.as_str() == lid {
                    self.tile_owner.swap_remove(&p);
                }
            }
        }
    }

    /// Once every [`TERRITORY_STEP`] ticks: make the territory layer look the
    /// way a mainstream civilisation map reads, without writing a single rule
    /// about what that should be. Three normalisations, each driven only by
    /// where the living actually are:
    ///
    /// * a lineage's settlement asserts its own reach — a circle of radius
    ///   `3 + tier` around the settlement centre (camp 4 … city 8), so
    ///   borders grow from what a tribe actually built, the way players of
    ///   civilisation games expect land to follow towns;
    /// * every claimed tile is re-validated against the anchors that hold it
    ///   — within 4 tiles of a living member's home, or inside the
    ///   settlement's reach. Tiles nothing anchors any more decay away, and
    ///   the whole claim set of a lineage with no living members goes too:
    ///   the land of the dead stops shadowing the map;
    /// * any tile still claimed by two lineages (a save made before claims
    ///   became exclusive, or an old conquest ledger) is adjudicated to the
    ///   lineage whose nearest anchor is closer — no permanent "contested"
    ///   speckle, only the genuinely disputed front between two neighbours.
    ///
    /// No anchor is scripted: where people live and what they built is the
    /// whole input, and the pass is idempotent with the daily claims.
    pub(crate) fn normalize_territory(&mut self) {
        // Living members' homes, per lineage: the fine-grained anchors.
        let mut homes: HashMap<crate::intern::Sym, Vec<(i32, i32)>> = HashMap::default();
        for o in self.organisms.iter().filter(|o| o.alive) {
            homes
                .entry(o.lineage_id)
                .or_default()
                .push((o.home_x as i32, o.home_y as i32));
        }

        // Settlement reach, per lineage: the coarse anchor. Only lineages
        // with living members keep land at all — a settlement of the dead
        // is an empty house, not a claim.
        let mut settlement_reach: HashMap<crate::intern::Sym, ((i32, i32), i32)> = HashMap::default();
        for settlement in crate::sim::civ::settlements::snapshots(self) {
            let lid: crate::intern::Sym = settlement.lineage_id.as_str().into();
            if homes.contains_key(&lid) {
                let radius = 3 + i32::from(settlement.tier);
                settlement_reach.insert(lid, ((settlement.center[0], settlement.center[1]), radius));
            }
        }

        // Land of the dead goes first: no members, no anchors, no claim.
        let dead: Vec<crate::intern::Sym> = self
            .territory
            .keys()
            .copied()
            .filter(|lid| !homes.contains_key(lid))
            .collect();
        for lid in dead {
            if let Some(tiles) = self.territory.shift_remove(&lid) {
                for t in tiles {
                    if let Some(owner) = self.tile_owner.get(&t) {
                        if owner == &lid {
                            self.tile_owner.swap_remove(&t);
                        }
                    }
                }
            }
        }

        // The settlement asserts its reach — a passive claim: it fills the
        // tribe's own ground and takes only unheld land.
        for (lid, ((cx, cy), radius)) in settlement_reach.iter() {
            let lid_str = lid.to_string();
            let (cx, cy) = (*cx, *cy);
            let radius = *radius;
            self.claim_territory_with(&lid_str, cx, cy, radius, Claim::Passive);
        }

        // The physical footprint: a living lineage's operational buildings
        // (r=3) and farm plots (r=2) are occupation the same way a home is.
        // This is what ties the drawn border to where the houses actually
        // stand — before, a village's granary, forge and fields sat outside
        // the border the map drew around it.
        let mut buildings: HashMap<crate::intern::Sym, Vec<(i32, i32)>> = HashMap::default();
        for b in self.buildings.iter() {
            if !b.is_operational() {
                continue;
            }
            if let Some(owner) = &b.owner_lineage {
                if homes.contains_key(owner) {
                    buildings.entry(*owner).or_default().push((b.x, b.y));
                }
            }
        }
        let mut farms: HashMap<crate::intern::Sym, Vec<(i32, i32)>> = HashMap::default();
        for f in self.farms.iter() {
            let owner: crate::intern::Sym = f.owner_lineage.as_str().into();
            if homes.contains_key(&owner) {
                farms.entry(owner).or_default().push((f.x, f.y));
            }
        }
        for (lid, sites) in buildings.iter() {
            let lid_str = lid.to_string();
            for &(x, y) in sites {
                self.claim_territory_with(&lid_str, x, y, 2, Claim::Passive);
            }
        }
        for (lid, sites) in farms.iter() {
            let lid_str = lid.to_string();
            for &(x, y) in sites {
                self.claim_territory_with(&lid_str, x, y, 2, Claim::Passive);
            }
        }

        // Re-validate every claimed tile against its lineage's anchors.
        const HOME_ANCHOR: i32 = 4;
        const BUILDING_ANCHOR: i32 = 2;
        const FARM_ANCHOR: i32 = 2;
        let anchored = |lid: &crate::intern::Sym, (tx, ty): (i32, i32)| -> bool {
            if let Some(((cx, cy), radius)) = settlement_reach.get(lid) {
                let dx = tx - cx;
                let dy = ty - cy;
                if dx * dx + dy * dy <= radius * radius {
                    return true;
                }
            }
            if buildings.get(lid).is_some_and(|bs| {
                bs.iter()
                    .any(|&(x, y)| (tx - x).abs().max((ty - y).abs()) <= BUILDING_ANCHOR)
            }) {
                return true;
            }
            if farms.get(lid).is_some_and(|fs| {
                fs.iter()
                    .any(|&(x, y)| (tx - x).abs().max((ty - y).abs()) <= FARM_ANCHOR)
            }) {
                return true;
            }
            homes.get(lid).is_some_and(|hs| {
                hs.iter()
                    .any(|&(hx, hy)| (tx - hx).abs().max((ty - hy).abs()) <= HOME_ANCHOR)
            })
        };

        // Tiles claimed by more than one lineage (pre-exclusive saves):
        // the nearer anchor's lineage keeps it, decided in one pass over
        // the whole map so the adjudication is order-independent.
        let mut claim_count: HashMap<(i32, i32), Vec<crate::intern::Sym>> = HashMap::default();
        for (lid, tiles) in self.territory.iter() {
            for &t in tiles.iter() {
                claim_count.entry(t).or_default().push(*lid);
            }
        }
        let mut adjudicated: Vec<((i32, i32), crate::intern::Sym, crate::intern::Sym)> = Vec::new();
        for (t, claimers) in claim_count.iter() {
            if claimers.len() < 2 {
                continue;
            }
            let mut best: Option<(i32, &crate::intern::Sym)> = None;
            for lid in claimers.iter() {
                let d = nearest_anchor_distance(lid, *t, &settlement_reach, &homes, &buildings, &farms);
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, lid));
                }
            }
            if let Some((_, keeper)) = best {
                for lid in claimers.iter() {
                    if lid != keeper {
                        adjudicated.push((*t, *lid, *keeper));
                    }
                }
            }
        }
        for (t, loser, keeper) in adjudicated {
            if let Some(tiles) = self.territory.get_mut(&loser) {
                tiles.swap_remove(&t);
            }
            // The adjudicated winner takes the inverse entry with the tile,
            // whoever it pointed at before, so the ledger and the map agree.
            self.tile_owner.insert(t, keeper);
        }

        // Decay: keep what an anchor holds, drop the rest.
        for (lid, tiles) in self.territory.iter_mut() {
            let stale: Vec<(i32, i32)> = tiles.iter().copied().filter(|&t| !anchored(lid, t)).collect();
            for t in stale {
                tiles.swap_remove(&t);
                if let Some(owner) = self.tile_owner.get(&t) {
                    if owner == lid {
                        self.tile_owner.swap_remove(&t);
                    }
                }
            }
        }

        // Lineages with no land left keep no empty set.
        self.territory.retain(|_, tiles| !tiles.is_empty());
    }

    pub(super) fn apply_conquests(&mut self) {
        use crate::sim::warfare::BattleOutcome;
        let now = self.tick_count;
        let conquests: Vec<(String, String, (i32, i32))> = self
            .battles
            .iter()
            .filter(|b| b.ended_tick == Some(now))
            .filter_map(|b| {
                let (loser, winner) = match b.outcome {
                    Some(BattleOutcome::AttackerVictory) => (b.defenders.first()?, b.attackers.first()?),
                    Some(BattleOutcome::DefenderVictory) => (b.attackers.first()?, b.defenders.first()?),
                    _ => return None,
                };
                if loser == winner {
                    return None;
                }
                Some((loser.clone(), winner.clone(), b.location))
            })
            .collect();
        for (loser, winner, (lx, ly)) in conquests {
            // The conqueror's collective mind is pressed into the beaten
            // one's: the dimensions the losers were leaning on are
            // suppressed (see `civ::society::mindnet`).
            crate::sim::civ::society::mindnet::mind_strike(
                self,
                &crate::intern::Sym::from(loser.as_str()),
                &crate::intern::Sym::from(winner.as_str()),
            );
            let Some(loser_tiles) = self.territory.get(loser.as_str()).cloned() else {
                continue;
            };
            let r = 14;
            let taken: Vec<(i32, i32)> = loser_tiles
                .iter()
                .copied()
                .filter(|&(x, y)| (x - lx).abs() <= r && (y - ly).abs() <= r)
                .collect();
            if taken.len() < 4 {
                continue;
            }
            if let Some(lset) = self.territory.get_mut(loser.as_str()) {
                for t in &taken {
                    lset.swap_remove(t);
                }
            }
            let wset = self.territory.entry(winner.clone().into()).or_default();
            for &t in &taken {
                wset.insert(t);
                // A conquest is a transfer: the inverse map says the
                // winner now, so rival pressure and the border the player
                // sees agree with the ledger.
                self.tile_owner.insert(t, winner.clone().into());
            }
            let taken_set: crate::hashing::FxHashSet<(i32, i32)> = taken.iter().copied().collect();
            let mut buildings_captured = false;
            let winner_towns: Vec<(u32, crate::sim::civ::civ_tick::town::Town)> = self
                .towns
                .iter()
                .filter(|t| t.lineage == winner)
                .map(|t| (t.id, t.clone()))
                .collect();
            for b in self.buildings.iter_mut() {
                if taken_set.contains(&(b.x, b.y)) {
                    b.owner_lineage = Some(winner.clone().into());
                    b.town = winner_towns
                        .iter()
                        .map(|(id, t)| (t.distance(b.x, b.y), *id))
                        .filter(|&(d, _)| d <= crate::sim::civ::civ_tick::town::PARENT_REACH)
                        .min()
                        .map(|(_, id)| id);
                    buildings_captured = true;
                }
            }
            if buildings_captured {
                self.building_state_revision = self.building_state_revision.wrapping_add(1);
            }
            let wname = self
                .lineage_names
                .get(&winner)
                .cloned()
                .unwrap_or_else(|| winner.clone());
            let lname = self
                .lineage_names
                .get(&loser)
                .cloned()
                .unwrap_or_else(|| loser.clone());
            let line = format!(
                "\u{2694}\u{FE0F} The {} conquered {} tiles of {} land.",
                wname,
                taken.len(),
                lname
            );
            push_event(&mut self.events, now, "milestone", "world", &line);
            self.headlines.push_back((now, line));
            while self.headlines.len() > 80 {
                self.headlines.pop_front();
            }
        }
    }
}

/// Squared distance from `t` to the nearest thing that anchors lineage
/// `lid` to the land — its settlement's centre, or any of its members'
/// homes. Used only to adjudicate tiles two lineages both still claim.
#[allow(clippy::too_many_arguments)]
fn nearest_anchor_distance(
    lid: &crate::intern::Sym,
    t: (i32, i32),
    settlement_reach: &HashMap<crate::intern::Sym, ((i32, i32), i32)>,
    homes: &HashMap<crate::intern::Sym, Vec<(i32, i32)>>,
    buildings: &HashMap<crate::intern::Sym, Vec<(i32, i32)>>,
    farms: &HashMap<crate::intern::Sym, Vec<(i32, i32)>>,
) -> i32 {
    let mut best = i32::MAX;
    if let Some(((cx, cy), _radius)) = settlement_reach.get(lid) {
        let dx = t.0 - cx;
        let dy = t.1 - cy;
        best = best.min(dx * dx + dy * dy);
    }
    for sites in [buildings.get(lid), farms.get(lid)].into_iter().flatten() {
        for &(sx, sy) in sites {
            let dx = t.0 - sx;
            let dy = t.1 - sy;
            best = best.min(dx * dx + dy * dy);
        }
    }
    if let Some(hs) = homes.get(lid) {
        for &(hx, hy) in hs {
            let dx = t.0 - hx;
            let dy = t.1 - hy;
            best = best.min(dx * dx + dy * dy);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lay dry ground under every tile the tests touch: a seed's water must
    /// not decide whether land can be claimed at all.
    fn lay_ground(sim: &mut Simulation) {
        for x in 88..=140 {
            for y in 92..=108 {
                sim.grid.set(x, y, Tile::Grass);
            }
        }
    }

    fn org(lineage: &str, x: f32, y: f32) -> Organism {
        let mut o = Organism::new(
            format!("{lineage}-{x}-{y}"),
            "test".into(),
            x,
            y,
            0,
            "m".into(),
            lineage,
            4000,
            Default::default(),
        );
        o.alive = true;
        o.home_x = x;
        o.home_y = y;
        o
    }

    fn set_of(sim: &Simulation, lineage: &str) -> usize {
        sim.territory.get(lineage).map(|t| t.len()).unwrap_or(0)
    }

    fn claimed_by(sim: &Simulation, tile: (i32, i32)) -> Option<String> {
        sim.tile_owner.get(&tile).map(|lid| lid.to_string())
    }

    #[test]
    fn passive_claims_leave_held_land_alone() {
        let mut sim = Simulation::new(3);
        sim.organisms.clear();
        sim.buildings.clear();
        lay_ground(&mut sim);
        sim.organisms.push(org("oak", 100., 100.));
        sim.organisms.push(org("elm", 106., 100.));
        sim.rebuild_lineage_aggregates();
        // Both homes stamp a radius that overlaps the other's ground.
        sim.claim_territory("oak", 100, 100, 4);
        let oak_before = set_of(&sim, "oak");
        assert!(oak_before > 0);
        sim.claim_territory("elm", 106, 100, 4);
        // Elm's stamp could not take any tile oak already held, and oak
        // lost none of its ground to elm's daily re-stamp: no flicker.
        assert_eq!(set_of(&sim, "oak"), oak_before);
        for &t in sim.territory.get("oak").unwrap() {
            assert_eq!(claimed_by(&sim, t).as_deref(), Some("oak"));
        }
        // Elm still got the tiles only it reaches.
        assert!(set_of(&sim, "elm") > 0);
    }

    #[test]
    fn an_assertive_claim_transfers_held_land() {
        let mut sim = Simulation::new(5);
        sim.organisms.clear();
        sim.buildings.clear();
        lay_ground(&mut sim);
        sim.organisms.push(org("oak", 100., 100.));
        sim.organisms.push(org("elm", 100., 100.));
        sim.rebuild_lineage_aggregates();
        sim.claim_territory("oak", 100, 100, 4);
        let tile = *sim.territory.get("oak").unwrap().iter().next().unwrap();
        assert_eq!(claimed_by(&sim, tile).as_deref(), Some("oak"));
        // A seizure: elm takes the ground oak held.
        sim.claim_territory_with("elm", 100, 100, 4, Claim::Assertive);
        assert!(set_of(&sim, "elm") > 0);
        assert!(
            !sim.territory.get("elm").unwrap().contains(&tile)
                || !sim.territory.get("oak").unwrap().contains(&tile),
            "a transfer leaves the tile in exactly one set"
        );
        assert!(
            sim.territory.values().filter(|s| s.contains(&tile)).count() <= 1,
            "no permanent overlap: the old holder's entry went with the land"
        );
    }

    #[test]
    fn normalize_releases_the_deads_land() {
        let mut sim = Simulation::new(7);
        sim.organisms.clear();
        sim.buildings.clear();
        lay_ground(&mut sim);
        let mut a = org("oak", 100., 100.);
        a.alive = true;
        sim.organisms.push(a);
        let mut dead = org("ash", 120., 120.);
        dead.alive = false;
        sim.organisms.push(dead);
        sim.rebuild_lineage_aggregates();
        sim.claim_territory("ash", 120, 120, 3);
        assert!(set_of(&sim, "ash") > 0);
        sim.normalize_territory();
        // The dead lineage's land releases; the living lineage keeps its own.
        assert_eq!(set_of(&sim, "ash"), 0);
        assert!(sim.territory.get("ash").is_none());
        assert!(set_of(&sim, "oak") > 0);
    }

    #[test]
    fn normalize_decays_tiles_no_anchor_holds() {
        let mut sim = Simulation::new(9);
        sim.organisms.clear();
        sim.buildings.clear();
        lay_ground(&mut sim);
        sim.organisms.push(org("oak", 100., 100.));
        sim.rebuild_lineage_aggregates();
        sim.claim_territory("oak", 100, 100, 4);
        // A stale satellite: a tile claimed long ago, now near nothing.
        sim.territory.entry("oak".into()).or_default().insert((140, 100));
        sim.tile_owner.insert((140, 100), "oak".into());
        sim.normalize_territory();
        assert!(
            !sim.territory.get("oak").unwrap().contains(&(140, 100)),
            "the anchorless satellite decays"
        );
        assert!(
            claimed_by(&sim, (140, 100)).is_none(),
            "its inverse entry goes too"
        );
    }

    #[test]
    fn normalize_adjudicates_overlap_to_the_nearest_anchor() {
        let mut sim = Simulation::new(11);
        sim.organisms.clear();
        sim.buildings.clear();
        lay_ground(&mut sim);
        sim.organisms.push(org("oak", 100., 100.));
        sim.organisms.push(org("elm", 105., 100.));
        sim.rebuild_lineage_aggregates();
        // An old-save style double claim: both sets carry the same tile,
        // and both lineages anchor it (their settlements each reach it).
        let shared = (103, 100);
        sim.territory.entry("oak".into()).or_default().insert(shared);
        sim.territory.entry("elm".into()).or_default().insert(shared);
        sim.tile_owner.insert(shared, "oak".into());
        sim.normalize_territory();
        let holders = sim.territory.values().filter(|s| s.contains(&shared)).count();
        assert_eq!(holders, 1, "the overlap is adjudicated, not accumulated");
        assert!(
            sim.territory.get("elm").unwrap().contains(&shared),
            "the nearer anchor (elm's settlement at 105) keeps the shared tile"
        );
        assert_eq!(claimed_by(&sim, shared).as_deref(), Some("elm"));
    }

    #[test]
    fn buildings_and_farms_are_the_footprint() {
        use crate::sim::buildings::{Building, BuildingKind};
        use crate::sim::tech::agriculture::Farm;
        let mut sim = Simulation::new(17);
        sim.organisms.clear();
        sim.buildings.clear();
        sim.farms.clear();
        lay_ground(&mut sim);
        // A lineage whose home village sits at 100,100... and whose
        // granary stands away at 130,130, with a field at 135,130.
        sim.organisms.push(org("oak", 100., 100.));
        let mut granary = Building::new(1, BuildingKind::Granary, 130, 130, Some("oak".into()), 0);
        granary.condition = 1.0;
        sim.buildings.push(granary);
        sim.farms.push(Farm {
            id: 1,
            x: 135,
            y: 130,
            owner_lineage: "oak".into(),
            crop: crate::sim::tech::agriculture::CropKind::Wheat,
            planted_tick: 0,
            ready_tick: 100,
            harvested: false,
            prepared: false,
            season_timed: false,
            withered: false,
        });
        sim.rebuild_lineage_aggregates();
        sim.normalize_territory();
        let tiles = sim.territory.get("oak").unwrap();
        // The distant building and its plot are inside the border: the
        // footprint is the claim, wherever the buildings actually stand.
        assert!(tiles.contains(&(130, 130)), "the granary's ground is ours");
        assert!(tiles.contains(&(132, 130)), "the disc around it is ours");
        assert!(tiles.contains(&(135, 130)), "the field is ours");
        // And they survive decay, because they are anchors themselves.
        sim.normalize_territory();
        assert!(sim.territory.get("oak").unwrap().contains(&(130, 130)));
    }

    #[test]
    fn the_settlement_asserts_its_reach() {
        let mut sim = Simulation::new(13);
        sim.organisms.clear();
        sim.buildings.clear();
        lay_ground(&mut sim);
        // A cluster of residents with homes: the settlement census places
        // their settlement at the middle of the cluster, and normalize
        // asserts a radius around it — even before any home stamped.
        for i in 0..5 {
            sim.organisms.push(org("oak", 100. + i as f32, 100.));
        }
        sim.rebuild_lineage_aggregates();
        sim.normalize_territory();
        let tiles = sim.territory.get("oak").map(|t| t.len()).unwrap_or(0);
        // Tier 0 (wilderness) reach is radius 3: at least a dozen tiles.
        assert!(
            tiles >= 12,
            "the settlement's own reach is claimed: {tiles} tiles"
        );
        assert!(sim.territory.get("oak").unwrap().contains(&(102, 100)));
    }
}
