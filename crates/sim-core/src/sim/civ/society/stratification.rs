//! Emergent social structure (the "stratification" layer).
//!
//! Nothing here declares a class, casts a role or hands anyone a script. The
//! module only watches what the economy and the bodies already do, and feeds
//! what it sees back into the levers the simulation already has:
//!
//! * **Patronage.** When one lineage keeps another alive — a kitchen that
//!   feeds its neighbours meal after meal, caravans that keep a settlement's
//!   bins from running dry — the fed lineage's bond to the feeder
//!   accumulates. A bond whose strength reaches [`PATRON_ACTIVE`], and whose
//!   patron then holds strictly more than [`PATRON_SHARE`] of the dependent's
//!   outside supply, becomes active: the dependent's perception key gains a
//!   social-position character, its ε-greedy exploration is steered to the
//!   trade-and-comply side, its children's Q tables mutate less (trial is
//!   dearer for the bound), and the words its children inherit for the
//!   social register drift in the deferent direction while the patron's
//!   drift the commanding way. The bond decays when the feeding stops, and
//!   everything above with it. A lineage can be patron to one and dependent
//!   on another at once — a chain, not a caste.
//!
//! * **The path lock.** Every [`PATH_STEP`] ticks each tribe's members' own
//!   Q tables are sampled per action family. A tribe that has poured most
//!   of its positive learning into one family, with enough people to match,
//!   has its members' Q entries for the *other* skill families eroded a
//!   little each period. Switching paths is not forbidden — it is simply
//!   forgotten, one small write at a time, exactly the way a farming line
//!   loses its grandparents' eye for the wild.
//!
//! The module owns no narrative: wars, revolts and reconciliations stay
//! where they already are (warfare, unrest, diplomacy). This file only
//! makes the economy's imbalances visible to learning, inheritance and
//! language, and lets those do the rest.

use crate::hashing::FxHashMap as HashMap;
use crate::intern::Sym;
use crate::sim::simulation::Simulation;
use crate::sim::world_events::push_event;
use serde::{Deserialize, Serialize};

/// A patronage bond, keyed `(dependent lineage, patron lineage)`.
///
/// Strength is accumulated feed events; `active` is the evaluation state
/// from the last [`tick_patronage`] (a bond only shapes behaviour while one
/// patron holds more than half the dependent's outside supply). Persisted
/// with the world, so a society keeps its debts across saves.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct PatronBond {
    pub strength: f32,
    pub active: bool,
}

/// What a lineage's position in the patronage web is this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PatronRole {
    #[default]
    Free,
    /// This lineage is kept alive by another.
    Dependent,
    /// This lineage keeps at least one other alive.
    Patron,
    /// Both at once — a middle rung in the chain.
    Both,
}

impl PatronRole {
    /// The character the perception key writes for this position. '.' keeps
    /// the key valid for lineages outside any bond.
    pub fn key_char(self) -> char {
        match self {
            PatronRole::Free => '.',
            PatronRole::Dependent => 'd',
            PatronRole::Patron => 'p',
            PatronRole::Both => 'b',
        }
    }
}

/// Feed events accumulate, and bonds are re-evaluated, on this beat (the
/// fiscal cadence).
pub(crate) const PATRON_STEP: u64 = 240;
/// Strength a sustained bond reaches before it can shape anyone's behaviour.
pub(crate) const PATRON_ACTIVE: f32 = 8.0;
/// Share of a dependent's outside supply one patron must *exceed* to bind
/// it: two patrons feeding equally leave the dependent bound to neither.
pub(crate) const PATRON_SHARE: f32 = 0.5;
/// Strength bonds lose each evaluation; a stopped kitchen unbinds in a few
/// of a person's days, not a generation.
const PATRON_DECAY: f32 = 0.75;
/// A kitchen meal or a staple caravan's worth of dependence.
const FEED_EVENT: f32 = 1.0;
/// Strength below which a bond is dropped outright.
const PATRON_GONE: f32 = 1.0;

/// Sampling and erosion run on this beat.
pub(crate) const PATH_STEP: u64 = 600;
/// Share of a tribe's positive Q mass one family must exceed to lock the
/// path.
const PATH_DOMINANT_SHARE: f32 = 0.55;
/// Fewest living people for a specialization to count.
const PATH_MIN_POPULATION: usize = 24;
/// How much of an off-path skill's value survives each erosion period.
const PATH_EROSION: f32 = 0.94;
/// Members of a tribe sampled for its family profile.
const PATH_SAMPLE: usize = 8;

impl Simulation {
    /// Record that the dependent lineage was kept going by the patron's
    /// goods or table: the raw feed event patronage runs on.
    pub(crate) fn record_patronage_feed(&mut self, dependent: &Sym, patron: &Sym) {
        if dependent == patron {
            return;
        }
        let bond = self.patronage.entry((*dependent, *patron)).or_default();
        bond.strength = (bond.strength + FEED_EVENT).min(64.0);
    }

    /// The lineage's position in the patronage web this tick. A bond only
    /// counts while its patron holds more than half the dependent's
    /// outside supply — measured on the live map, not the saved `active`
    /// flag, so both agree the moment the tick re-evaluates them.
    pub(crate) fn patron_role(&self, lineage: &Sym) -> PatronRole {
        let mut dependent = false;
        let mut patron = false;
        let mut outside_supply = 0.0f32;
        for ((dep, _), bond) in self.patronage.iter() {
            if dep == lineage {
                outside_supply += bond.strength;
            }
        }
        for ((dep, pat), bond) in self.patronage.iter() {
            if bond.strength < PATRON_ACTIVE || bond.strength <= outside_supply * PATRON_SHARE {
                continue;
            }
            if dep == lineage {
                dependent = true;
            }
            if pat == lineage {
                patron = true;
            }
        }
        match (dependent, patron) {
            (true, true) => PatronRole::Both,
            (true, false) => PatronRole::Dependent,
            (false, true) => PatronRole::Patron,
            (false, false) => PatronRole::Free,
        }
    }

    /// The perception-key character for a lineage's patronage position.
    pub(crate) fn patronage_char(&self, lineage: &Sym) -> char {
        self.patron_role(lineage).key_char()
    }

    /// How much word borrowing survives between the two lineages: a
    /// patronage pair keeps its tongues apart, so the words themselves come
    /// to mark who stands where. Bonds below the active strength borrow as
    /// strangers do. The pair is what matters — a dependent borrows freely
    /// from every tribe that does not feed it.
    pub(crate) fn borrow_factor(&self, a: &Sym, b: &Sym) -> f32 {
        pair_borrow_factor(&self.patronage, a, b)
    }
}

/// The pair-level borrowing rate, for the social passes that hold the
/// patronage map but not the whole simulation: how much word borrowing
/// survives between two lineages when a patronage bond is active between
/// them. Strangers, and bonds too new to count, borrow at the full rate.
pub(crate) fn pair_borrow_factor(patronage: &HashMap<(Sym, Sym), PatronBond>, a: &Sym, b: &Sym) -> f32 {
    let bound = patronage
        .get(&(*a, *b))
        .or_else(|| patronage.get(&(*b, *a)))
        .is_some_and(|bond| bond.strength >= PATRON_ACTIVE);
    if bound {
        0.35
    } else {
        1.0
    }
}

/// Once a [`PATRON_STEP`]: decay every bond, drop the dead ones, and
/// re-evaluate which pairs are active. State transitions are announced to
/// the event log; that is the only narrative the module allows itself.
pub(crate) fn tick_patronage(sim: &mut Simulation, tick: u64) {
    for bond in sim.patronage.values_mut() {
        bond.strength *= PATRON_DECAY;
    }
    sim.patronage.retain(|_, bond| bond.strength >= PATRON_GONE);

    let transitions: Vec<((Sym, Sym), bool)> = {
        let mut outside_supply: HashMap<Sym, f32> = HashMap::default();
        for ((dependent, _), bond) in sim.patronage.iter() {
            *outside_supply.entry(*dependent).or_insert(0.0) += bond.strength;
        }
        sim.patronage
            .iter()
            .filter_map(|(pair, bond)| {
                let supply = outside_supply.get(&pair.0).copied().unwrap_or(0.0);
                let active = bond.strength >= PATRON_ACTIVE && bond.strength > supply * PATRON_SHARE;
                (active != bond.active).then_some((*pair, active))
            })
            .collect()
    };
    for ((dependent, patron), active) in transitions {
        if let Some(bond) = sim.patronage.get_mut(&(dependent, patron)) {
            bond.active = active;
        }
        announce(sim, &dependent, &patron, active, tick);
    }
}

fn announce(sim: &mut Simulation, dependent: &Sym, patron: &Sym, binding: bool, tick: u64) {
    let dep_name = sim
        .lineage_names
        .get(dependent.as_str())
        .cloned()
        .unwrap_or_else(|| dependent.to_string());
    let pat_name = sim
        .lineage_names
        .get(patron.as_str())
        .cloned()
        .unwrap_or_else(|| patron.to_string());
    let (etype, detail) = if binding {
        (
            "patronage",
            format!("{dep_name} now lives off {pat_name}'s tables and stores."),
        )
    } else {
        (
            "patronage",
            format!("{dep_name} no longer depends on {pat_name}."),
        )
    };
    push_event(&mut sim.events, tick, etype, &dep_name, &detail);
}

/// The coarse action families the path lock groups learned values by. The
/// discriminants are the array indices used for profiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Family {
    Move = 0,
    /// Eating and drinking as they happen: the body's immediates.
    Vitals = 1,
    /// The wild side of staying fed: roots, gathering, carried food.
    Forage = 2,
    /// The tamed side: fields, grown food, the late food trades.
    Farm = 3,
    Trade = 4,
    Force = 5,
    Build = 6,
    Social = 7,
    Other = 8,
}

const FAMILIES: usize = 9;

/// One family per action id, by the same range tables the decision
/// directives use, first match wins — the ranges overlap where the
/// directives do, so the arms run narrow-interest-first: a sale is Trade
/// before it is anything else, a hunt is Force, a build is Build. Only the
/// body's own immediates (movement, eating, drinking) are fenced off from
/// erosion — a path lock must not take the walking or the day's meal out
/// of a tribe; the *skills* around them may be forgotten.
pub(crate) fn action_family(action: usize) -> Family {
    match action {
        0..=7 => Family::Move,
        94
        | 276..=295
        | 1680..=1729
        | 2700..=2749
        | 3180..=3229
        | 5100..=5149
        | 5220..=5269
        | 5460..=5509 => Family::Trade,
        12
        | 28
        | 96..=99
        | 102
        | 106
        | 121..=123
        | 193..=194
        | 198
        | 436..=439
        | 442..=446
        | 448
        | 451..=453
        | 455
        | 2179..=2189
        | 2203..=2208
        | 3660..=3709
        | 5820..=5869 => Family::Force,
        14..=15
        | 30..=31
        | 35..=50
        | 146..=147
        | 536..=537
        | 540..=589
        | 1320..=1369
        | 1620..=1668
        | 2580..=2629
        | 2880..=2989
        | 3300..=3349
        | 3540..=3589
        | 3720..=3829 => Family::Build,
        10 | 13 | 17 | 80..=95 | 107..=116 | 181..=200 | 221..=245 => Family::Social,
        8 | 9 | 18 | 19 => Family::Vitals,
        26..=27 | 29 | 32..=34 | 141..=145 | 148..=150 => Family::Forage,
        336..=355 | 1140..=1189 => Family::Farm,
        _ => Family::Other,
    }
}

/// Families whose learned values may erode under a path lock: everything
/// except movement and the body's immediates. Foraging erodes — that is
/// the point: a farming line does not lose the right to gather, it loses,
/// generation by generation, the eye for it.
fn erodable(family: Family) -> bool {
    !matches!(family, Family::Move | Family::Vitals)
}

/// Once a [`PATH_STEP`]: profile each tribe's positive learning per family;
/// a tribe whose profile concentrates, and whose population suffices, has
/// its members' off-path skill values eroded. The profile is not saved — the
/// next period rebuilds it from the tables that are.
pub(crate) fn tick_path_lock(sim: &mut Simulation) {
    let mut members: HashMap<Sym, Vec<usize>> = HashMap::default();
    for (i, org) in sim.organisms.iter().enumerate() {
        if org.alive {
            members.entry(org.lineage_id).or_default().push(i);
        }
    }
    for (_lid, idxs) in members {
        if idxs.len() < PATH_MIN_POPULATION {
            continue;
        }
        let stride = (idxs.len() / PATH_SAMPLE).max(1);
        let mut mass = [0f32; FAMILIES];
        let mut total = 0f32;
        for &i in idxs.iter().step_by(stride) {
            for row in sim.organisms[i].q_table.values() {
                for &(action, value) in row.iter() {
                    if value > 0.0 {
                        mass[action_family(action as usize) as usize] += value;
                        total += value;
                    }
                }
            }
        }
        if total <= 0.0 {
            continue;
        }
        let mut best = 0usize;
        let mut best_mass = f32::NEG_INFINITY;
        for (family, &m) in mass.iter().enumerate() {
            if m > best_mass {
                best_mass = m;
                best = family;
            }
        }
        if best_mass / total <= PATH_DOMINANT_SHARE {
            continue;
        }
        let dominant = best as u8;
        for &i in &idxs {
            for row in sim.organisms[i].q_table.values_mut() {
                for (action, value) in row.iter_mut() {
                    if *value <= 0.0 {
                        continue;
                    }
                    let family = action_family(*action as usize);
                    if erodable(family) && family as u8 != dominant {
                        *value *= PATH_EROSION;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(s: &str) -> Sym {
        Sym::from(s)
    }

    #[test]
    fn feed_events_bind_only_with_a_sustained_lead() {
        let mut sim = Simulation::new(7);
        let (d, p) = (sym("dawn"), sym("dusk"));
        for _ in 0..9 {
            sim.record_patronage_feed(&d, &p);
        }
        assert_eq!(sim.patron_role(&d), PatronRole::Dependent);
        assert_eq!(sim.patronage_char(&d), 'd');
        assert_eq!(sim.patronage_char(&p), 'p');
        assert_eq!(sim.borrow_factor(&d, &p), 0.35);
        // Feeding another patron just as much leaves the lead, and the
        // dependent, gone.
        let q = sym("tide");
        for _ in 0..9 {
            sim.record_patronage_feed(&d, &q);
        }
        assert_eq!(sim.patron_role(&d), PatronRole::Free);
    }

    #[test]
    fn bonds_decay_away_without_feeding() {
        let mut sim = Simulation::new(11);
        let (d, p) = (sym("dawn"), sym("dusk"));
        for _ in 0..16 {
            sim.record_patronage_feed(&d, &p);
        }
        assert_eq!(sim.patron_role(&d), PatronRole::Dependent);
        // Decay takes the bond below the active strength within a few
        // evaluations…
        for _ in 0..3 {
            tick_patronage(&mut sim, 240);
        }
        assert_eq!(sim.patron_role(&d), PatronRole::Free);
        assert!(!sim.patronage.is_empty());
        // …and then, given long enough, out of the map entirely.
        for _ in 0..10 {
            tick_patronage(&mut sim, 240);
        }
        assert!(sim.patronage.is_empty());
    }

    #[test]
    fn binding_and_unbinding_are_announced_once_each() {
        let mut sim = Simulation::new(13);
        let (d, p) = (sym("dawn"), sym("dusk"));
        for _ in 0..16 {
            sim.record_patronage_feed(&d, &p);
        }
        tick_patronage(&mut sim, 240);
        assert_eq!(sim.events.iter().filter(|e| e.etype == "patronage").count(), 1);
        // Strength is still above the threshold: no new announcement.
        tick_patronage(&mut sim, 240);
        assert_eq!(sim.events.iter().filter(|e| e.etype == "patronage").count(), 1);
        // Below it, the unbinding is announced — once.
        tick_patronage(&mut sim, 240);
        assert_eq!(sim.events.iter().filter(|e| e.etype == "patronage").count(), 2);
        for _ in 0..10 {
            tick_patronage(&mut sim, 240);
        }
        assert_eq!(sim.events.iter().filter(|e| e.etype == "patronage").count(), 2);
    }

    #[test]
    fn families_split_the_action_space_coarsely() {
        assert_eq!(action_family(0), Family::Move);
        assert_eq!(action_family(8), Family::Vitals);
        assert_eq!(action_family(32), Family::Forage);
        assert_eq!(action_family(1140), Family::Farm);
        assert_eq!(action_family(94), Family::Trade);
        assert_eq!(action_family(12), Family::Force);
        assert_eq!(action_family(545), Family::Build);
        assert!(matches!(action_family(21), Family::Social | Family::Other));
    }

    #[test]
    fn off_path_values_erode_under_a_lock() {
        let mut sim = Simulation::new(17);
        let lid = sym("plow");
        // A tribe of twenty-five people with most of its positive learning
        // in one family, and a stray high forage value to erode.
        sim.organisms.clear();
        for i in 0..25 {
            let mut o = crate::organism::organism::Organism::new(
                format!("p{i}"),
                format!("p{i}"),
                10.0 + i as f32,
                10.0,
                0,
                format!("m{i}"),
                lid,
                4000,
                Default::default(),
            );
            o.alive = true;
            o.q_table.insert(
                "0000XXXX00 0N0A0'0'000'SA.".to_string(),
                vec![(545, 6.0), (32, 2.0), (0, 1.0)],
            );
            sim.organisms.push(o);
        }
        // 25 * 6.0 build mass vs 25 * (2.0 subsist + 1.0 move): build
        // dominates past the lock threshold.
        tick_path_lock(&mut sim);
        let row = sim.organisms[0].q_table.values().next().cloned().unwrap();
        let forage = row.iter().find(|&&(a, _)| a == 32).copied().unwrap().1;
        let build = row.iter().find(|&&(a, _)| a == 545).copied().unwrap().1;
        let walk = row.iter().find(|&&(a, _)| a == 0).copied().unwrap().1;
        assert!(
            (forage - 2.0 * PATH_EROSION).abs() < 1e-6,
            "forage eroded: {forage}"
        );
        assert_eq!(build, 6.0, "the dominant family is untouched");
        assert_eq!(walk, 1.0, "movement never erodes");
    }
}
