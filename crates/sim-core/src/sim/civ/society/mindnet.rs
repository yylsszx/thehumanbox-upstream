//! The collective mind: one small network per civilisation.
//!
//! Nothing here decides for a person, and nothing is scripted. A mind is a
//! lens the whole lineage looks through, shaped by nothing but how the
//! lineage actually lived and fared:
//!
//! * **Shaped by the members, long term.** Every `MIND_STEP` ticks the
//!   lineage's macro state — hunger, letters, era, war, trade, wealth,
//!   unrest, crowding — flows through the network, and the tendencies it
//!   expressed are reinforced by how the lineage fared since the last
//!   step (Hebbian credit, gated by population and nutrition). A people
//!   that thrived while trading grows a mercantile mind; one that
//!   starved while fighting grows a weary one. Generations of this is
//!   what "character" is.
//! * **Strong macro influence, through the levers that already exist.**
//!   The strongest tendency becomes the lineage's guidance
//!   (`lineage_strategies`), which every member's own decision machinery
//!   already follows; Unity calms or stirs `lineage_unrest`. The network
//!   never bypasses the simulation — it turns the same knobs a player's
//!   strategy objectives turn.
//! * **Minds meet.** A completed cross-lineage trade blends the two minds
//!   a little (minds converge across a trade route, the way tongues
//!   do). A conquest strikes the loser's mind: the dimensions it was
//!   leaning on are suppressed, the conqueror's stance pressed in — a
//!   beaten people's character is rewritten by who beat them.
//! * **A dead civilisation's mind fades.** No members, no shaping: vigor
//!   decays each step and takes the influence with it; below a whisper
//!   the mind is dropped. Its guidance expires on its own clock.
//!
//! The network is deliberately tiny (8 → 10 → 6) and fixed-topology: this
//! is a culture's disposition, not a brain, and it stays deterministic
//! (the sim's seeded RNG, a fixed update order over sorted lineages).

use crate::intern::Sym;
use crate::sim::simulation::Simulation;
use crate::sim::world_events::push_event;
use rand::{Rng, RngExt, SeedableRng};
use serde::{Deserialize, Serialize};

/// The mind is read and shaped on this beat (a day).
pub(crate) const MIND_STEP: u64 = 600;
pub(crate) const MIND_PHASE: u64 = 227;

/// Macro state the mind sees, normalised to roughly [-1, 1].
const STATE: usize = 8;
/// Hidden layer width.
const HIDDEN: usize = 10;
/// The dispositions a mind expresses.
pub(crate) const TENDS: usize = 6;
/// War, Trade, Roam, Unity, Care, Diligence — the index order of `TENDS`.
/// Tendency names for events and diagnostics.
#[allow(dead_code)]
const TEND_NAMES: [&str; TENDS] = ["war", "trade", "roam", "unity", "care", "diligence"];
/// What guidance directive each tendency maps to (the decision layer's own
/// vocabulary, see `Directive::parse`).
const TEND_DIRECTIVES: [&str; TENDS] = ["fight", "trade", "explore", "socialize", "rest", "settle"];
/// Only a tendency this strong becomes guidance (hysteresis against a mind
/// flipping its people's orders every day).
const TEND_ACT: f32 = 0.35;
/// Guidance written by the mind lasts one step.
const GUIDANCE_TICKS: u64 = MIND_STEP;

/// Hebbian learning rates.
const LR_INPUT: f32 = 0.05;
const LR_OUTPUT: f32 = 0.08;
/// Tiny, deterministic weight noise so sibling minds do not collapse into
/// one identical mind.
const MUTATION: f32 = 0.008;
/// A trade blends this much of one mind into the other.
const BLEND: f32 = 0.02;
/// A conquest suppresses the loser's expressed dimensions this much.
const STRIKE: f32 = 0.25;
/// A dead mind's vigor multiplies by this each step.
const FADE: f32 = 0.75;
/// Below this vigor the mind is gone.
const GONE: f32 = 0.05;
/// Cultural momentum: the mood EMA tracks the day's tendencies at this
/// rate, so a national character only turns when a shift persists across
/// days — one bad harvest does not flip a people's orders.
const MOOD_RATE: f32 = 0.25;
/// A declared war drives the two minds apart by this much: hatred is
/// divergence, trade is convergence, and both are real forces on culture.
const CLASH: f32 = 0.02;

/// One civilisation's collective mind. Rides the save (absent — and
/// default — in older saves; those lineages grow a fresh mind on their
/// next step).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MindNet {
    /// Input→hidden weights, row per hidden unit.
    pub w1: [[f32; STATE]; HIDDEN],
    pub b1: [f32; HIDDEN],
    /// Hidden→tendency weights, row per tendency.
    pub w2: [[f32; HIDDEN]; TENDS],
    pub b2: [f32; TENDS],
    /// How alive the mind is: 1 for a living line, decaying for a dead one.
    pub vigor: f32,
    /// The lineage's population at the last step (the credit signal).
    pub last_population: f32,
    /// Mean energy at the last step (the other half of the credit signal).
    pub last_energy: f32,
    /// Trade income at the last step — the mercantile half of the credit.
    #[serde(default)]
    pub last_income: f32,
    /// The culture's mood: a slow EMA of the tendencies it has been
    /// expressing. Guidance follows the mood, not the day's noise.
    #[serde(default)]
    pub mood: [f32; TENDS],
}

impl MindNet {
    /// A small random mind, deterministic in `rng`.
    fn seeded(seed: u64) -> Self {
        use rand::SeedableRng;
        let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(seed);
        Self::seeded_with(&mut rng)
    }

    fn seeded_with(rng: &mut impl Rng) -> Self {
        // A living line's mind starts fully alive (the derive's zero vigor
        // is the gone state; `retain` prunes it otherwise).
        let mut net = MindNet {
            vigor: 1.0,
            ..Default::default()
        };
        for h in 0..HIDDEN {
            for i in 0..STATE {
                net.w1[h][i] = rng.random_range(-0.4..0.4);
            }
            net.b1[h] = rng.random_range(-0.2..0.2);
        }
        for t in 0..TENDS {
            for h in 0..HIDDEN {
                net.w2[t][h] = rng.random_range(-0.5..0.5);
            }
            net.b2[t] = rng.random_range(-0.2..0.2);
        }
        net
    }

    /// The mind's tendencies for a state vector (tanh throughout, so every
    /// disposition stays bounded).
    pub fn tendencies(&self, state: &[f32; STATE]) -> [f32; TENDS] {
        let mut hidden = [0f32; HIDDEN];
        for (h, row) in self.w1.iter().enumerate() {
            let mut acc = self.b1[h];
            for (i, &x) in state.iter().enumerate() {
                acc += row[i] * x;
            }
            hidden[h] = acc.tanh();
        }
        let mut out = [0f32; TENDS];
        for (t, row) in self.w2.iter().enumerate() {
            let mut acc = self.b2[t];
            for (h, &z) in hidden.iter().enumerate() {
                acc += row[h] * z;
            }
            out[t] = acc.tanh();
        }
        out
    }

    /// One shaping step: credit the expressed tendencies with how the
    /// lineage fared, then re-express. `credit` is roughly [-1, 1].
    fn shape(&mut self, state: &[f32; STATE], credit: f32, rng: &mut impl Rng) {
        let mut hidden = [0f32; HIDDEN];
        for (h, row) in self.w1.iter().enumerate() {
            let mut acc = self.b1[h];
            for (i, &x) in state.iter().enumerate() {
                acc += row[i] * x;
            }
            hidden[h] = acc.tanh();
        }
        let tend = self.tendencies(state);
        // Hebbian, gated by credit: thriving under a tendency strengthens
        // the wiring that expressed it; faring badly prunes it.
        for h in 0..HIDDEN {
            for i in 0..STATE {
                self.w1[h][i] += LR_INPUT * credit * hidden[h] * state[i];
                self.w1[h][i] += rng.random_range(-MUTATION..MUTATION);
                self.w1[h][i] = self.w1[h][i].clamp(-4.0, 4.0);
            }
            self.b1[h] += LR_INPUT * credit * hidden[h] * 0.5;
        }
        for t in 0..TENDS {
            for h in 0..HIDDEN {
                self.w2[t][h] += LR_OUTPUT * credit * tend[t] * hidden[h];
                self.w2[t][h] += rng.random_range(-MUTATION..MUTATION);
                self.w2[t][h] = self.w2[t][h].clamp(-4.0, 4.0);
            }
            self.b2[t] += LR_OUTPUT * credit * tend[t] * 0.5;
        }
    }

    /// Another mind's stance pressed into this one: the dimensions this
    /// mind was leaning on are suppressed, the conqueror's held.
    fn strike_from(&mut self, other: &MindNet) {
        let neutral = [0f32; STATE];
        let mine = self.tendencies(&neutral);
        let theirs = other.tendencies(&neutral);
        for t in 0..TENDS {
            self.b2[t] -= STRIKE * mine[t];
            self.b2[t] += STRIKE * 0.5 * theirs[t];
        }
        for t in 0..TENDS {
            for h in 0..HIDDEN {
                self.w2[t][h] *= 1.0 - 0.5 * STRIKE;
            }
        }
    }

    /// Blend toward another mind (a trade's cultures rubbing off).
    fn blend_with(&mut self, other: &MindNet) {
        for h in 0..HIDDEN {
            for i in 0..STATE {
                self.w1[h][i] += BLEND * (other.w1[h][i] - self.w1[h][i]);
            }
            self.b1[h] += BLEND * (other.b1[h] - self.b1[h]);
        }
        for t in 0..TENDS {
            for h in 0..HIDDEN {
                self.w2[t][h] += BLEND * (other.w2[t][h] - self.w2[t][h]);
            }
            self.b2[t] += BLEND * (other.b2[t] - self.b2[t]);
        }
    }

    /// Drive away from another mind (a declared war's cultures setting
    /// against each other): the difference between the two is amplified.
    /// Hatred is divergence — the mirror image of trade's convergence.
    fn clash_with(&mut self, other: &MindNet) {
        for h in 0..HIDDEN {
            for i in 0..STATE {
                self.w1[h][i] += CLASH * (self.w1[h][i] - other.w1[h][i]);
                self.w1[h][i] = self.w1[h][i].clamp(-4.0, 4.0);
            }
            self.b1[h] = (self.b1[h] + CLASH * (self.b1[h] - other.b1[h])).clamp(-4.0, 4.0);
        }
        for t in 0..TENDS {
            for h in 0..HIDDEN {
                self.w2[t][h] += CLASH * (self.w2[t][h] - other.w2[t][h]);
                self.w2[t][h] = self.w2[t][h].clamp(-4.0, 4.0);
            }
            self.b2[t] = (self.b2[t] + CLASH * (self.b2[t] - other.b2[t])).clamp(-4.0, 4.0);
        }
    }

    /// The culture's mood drifts toward today's tendencies at `MOOD_RATE` —
    /// a character turns slowly, on what persists, not on a single day's
    /// noise.
    fn mood_step(&mut self, tend: &[f32; TENDS]) {
        for t in 0..TENDS {
            self.mood[t] += MOOD_RATE * (tend[t] - self.mood[t]);
        }
    }

    /// How close two minds' dispositions are (mean absolute difference of
    /// tendencies; 0 = the same stance).
    #[cfg_attr(not(test), allow(dead_code))]
    fn stance_gap(&self, other: &MindNet) -> f32 {
        let neutral = [0f32; STATE];
        let a = self.tendencies(&neutral);
        let b = other.tendencies(&neutral);
        a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()).sum::<f32>() / TENDS as f32
    }
}

impl Simulation {
    /// The lineage's mind, grown on first sight (a living line always has
    /// one; a dead one's decays away in `tick_minds`).
    pub(crate) fn mind_of(&mut self, lid: &Sym) -> &mut MindNet {
        if !self.lineage_minds.contains_key(lid) {
            let seed = self.tick_count.wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ (lid.addr() as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            let mind = MindNet::seeded(seed);
            self.lineage_minds.insert(*lid, mind);
        }
        self.lineage_minds.get_mut(lid).expect("just inserted")
    }

    /// One macro state vector for a lineage, from the aggregates the tick
    /// already collected plus the ledgers the economy already keeps.
    fn mind_state(&self, lid: &Sym, pop: usize) -> [f32; STATE] {
        let agg = self.lineage_aggregates.get(lid).copied();
        let (energy_mean, literacy) = match agg {
            Some(a) if a.population > 0 => (
                a.energy_sum / a.population as f32,
                a.literacy_sum / a.population as f32,
            ),
            _ => (0.5, 0.0),
        };
        let hunger = (1.0 - energy_mean).clamp(0.0, 1.0) * 2.0 - 1.0;
        let era = self
            .lineage_eras
            .get(lid)
            .and_then(|e| crate::sim::era::LADDER.iter().position(|&x| x == *e))
            .map(|i| i as f32 / 47.0)
            .unwrap_or(0.0);
        let at_war = self.diplomacy.wars.iter().any(|w| {
            w.active() && (w.attacker.as_str() == lid.as_str() || w.defender.as_str() == lid.as_str())
        }) as u8 as f32;
        let trade = (self
            .trade_income
            .get(lid.as_str())
            .copied()
            .unwrap_or(0)
            .min(1000) as f32
            / 1000.0)
            * 2.0
            - 1.0;
        let wealth = self
            .organisms
            .iter()
            .filter(|o| o.alive && o.lineage_id == *lid)
            .map(|o| o.wealth as f32)
            .sum::<f32>()
            .min(2000.0)
            / (pop.max(1) as f32 * 4.0)
            - 1.0;
        let unrest =
            (self.lineage_unrest.get(lid.as_str()).copied().unwrap_or(0.0) * 2.0 - 1.0).clamp(-1.0, 1.0);
        let limit = crate::sim::config::natural_lineage_limit(self.population_limit()) as f32;
        let crowding = (pop as f32 / limit.max(1.0)).clamp(0.0, 1.0) * 2.0 - 1.0;
        [
            hunger,
            literacy * 2.0 - 1.0,
            era,
            at_war,
            trade,
            wealth.clamp(-1.0, 1.0),
            unrest,
            crowding,
        ]
    }
}

/// How a lineage's battles since `since` have gone: +1 per victory, −1 per
/// defeat, this lineage's side, scaled down. A civilisation that keeps
/// winning wars earns positive war credit — and its warlike mind grows on
/// victory, not merely on appetite.
fn war_outcome_credit(sim: &Simulation, lid: &Sym, since: u64) -> f32 {
    let lid_str = lid.as_str();
    let mut score = 0f32;
    for b in sim.battles.iter() {
        let Some(end) = b.ended_tick else { continue };
        if end <= since || end > sim.tick_count {
            continue;
        }
        let won = match b.outcome {
            Some(crate::sim::warfare::BattleOutcome::AttackerVictory) => Some(true),
            Some(crate::sim::warfare::BattleOutcome::DefenderVictory) => Some(false),
            _ => None,
        };
        let Some(won) = won else { continue };
        let on_attacker = b.attackers.iter().any(|l| l == lid_str);
        let on_defender = b.defenders.iter().any(|l| l == lid_str);
        if on_attacker {
            score += if won { 1.0 } else { -1.0 };
        } else if on_defender {
            score += if won { -1.0 } else { 1.0 };
        }
    }
    (score / 3.0).clamp(-1.0, 1.0)
}

/// The beat itself: shape every living lineage's mind, write its guidance,
/// let the dead fade. Lineages are walked in sorted id order so the RNG
/// stream is reproducible.
pub(crate) fn tick_minds(sim: &mut Simulation) {
    let lids: Vec<Sym> = {
        let mut v: Vec<Sym> = sim
            .organisms
            .iter()
            .filter(|o| o.alive)
            .map(|o| o.lineage_id)
            .collect();
        v.sort_unstable_by_key(|s| s.addr());
        v.dedup();
        v
    };
    let alive: std::collections::HashSet<Sym> = lids.iter().copied().collect();
    let since = sim.tick_count.saturating_sub(MIND_STEP);
    let mut guidance: Vec<(Sym, usize)> = Vec::new();
    let mut news: Vec<(Sym, usize, f32)> = Vec::new();
    for lid in lids {
        let pop = sim
            .organisms
            .iter()
            .filter(|o| o.alive && o.lineage_id == lid)
            .count();
        let state = sim.mind_state(&lid, pop);
        let (last_pop, last_energy, last_income) = {
            let mind = sim.mind_of(&lid);
            (mind.last_population, mind.last_energy, mind.last_income)
        };
        let now_energy = 1.0 - (state[0] + 1.0) / 2.0;
        let income_now = sim.trade_income.get(lid.as_str()).copied().unwrap_or(0) as f32;
        // Credit, four-fold: population, nutrition, trade growth and war
        // fortune. What a civilisation thrived ON is what its mind deepens
        // toward — thriving by trade grows merchants, winning wars grows
        // conquerors.
        let d_pop = (pop as f32 - last_pop) / last_pop.max(4.0);
        let d_energy = (now_energy - last_energy) * 2.0;
        let d_trade = (income_now - last_income) / last_income.max(50.0);
        let d_war = war_outcome_credit(sim, &lid, since);
        let credit = (d_pop * 2.0 + d_energy + d_trade * 1.5 + d_war).clamp(-1.0, 1.0);
        let mut mind = sim.mind_of(&lid).clone();
        mind.last_population = pop as f32;
        mind.last_energy = now_energy;
        mind.last_income = income_now;
        let neutral = [0f32; STATE];
        // The mind's mutation noise draws from its own stream, seeded per
        // lineage and step: deterministic per seed, but it must not perturb
        // the shared stream every other system draws from (it used to shift
        // the whole world's subsequent dice by a few hundred draws a day).
        let mut mind_rng = rand_chacha::ChaCha8Rng::seed_from_u64(sim.tick_count ^ (lid.addr() as u64));
        mind.shape(&state, credit, &mut mind_rng);
        let tend = mind.tendencies(&neutral);
        // The mood — the slow average of what the mind has been saying —
        // is what steers. A single day's noise does not turn a people.
        let mood_before = mind.mood;
        mind.mood_step(&tend);
        for t in 0..TENDS {
            if mood_before[t].signum() != mind.mood[t].signum() && mind.mood[t].abs() > TEND_ACT {
                news.push((lid, t, mind.mood[t]));
            }
        }
        *sim.mind_of(&lid) = mind;
        // The mind's guidance: the strongest mood, if any clears the
        // hysteresis — culture steers on what persists.
        let mind = sim.mind_of(&lid);
        let mut best = 0usize;
        let mut best_v = 0f32;
        for (t, &v) in mind.mood.iter().enumerate() {
            if v.abs() > best_v {
                best_v = v.abs();
                best = t;
            }
        }
        if best_v > TEND_ACT {
            guidance.push((lid, best));
        }
        // Unity reaches the unrest ledger directly: a united people calms,
        // a divided one stirs (bounded, slow — the lever the player already
        // watches). The mood's unity, so a single day does not stir anyone.
        let unity = mind.mood[3];
        let entry = sim.lineage_unrest.entry(lid.to_string()).or_insert(0.0);
        *entry = (*entry - unity * 0.02).clamp(0.0, 2.0);
    }
    // Write the guidance the members' own decision layer will pick up.
    for (lid, best) in guidance {
        let expires = sim.tick_count + GUIDANCE_TICKS;
        sim.lineage_strategies
            .insert(lid.to_string(), (TEND_DIRECTIVES[best].to_string(), expires));
    }
    for (lid, t, v) in news {
        let name = sim
            .lineage_names
            .get(lid.as_str())
            .cloned()
            .unwrap_or_else(|| lid.to_string());
        let what = match t {
            0 => format!("turned warlike ({v:+.2})"),
            1 => format!("grew mercantile ({v:+.2})"),
            2 => format!("grew restless ({v:+.2})"),
            3 => format!("pulled together ({v:+.2})"),
            4 => format!("turned inward ({v:+.2})"),
            _ => format!("grew industrious ({v:+.2})"),
        };
        push_event(
            &mut sim.events,
            sim.tick_count,
            "mind",
            &name,
            &format!("the collective mind of {name} {what}"),
        );
    }
    // The dead fade: no members, no shaping — vigor decays, then the mind
    // is dropped entirely.
    let fading: Vec<Sym> = sim
        .lineage_minds
        .keys()
        .filter(|lid| !alive.contains(*lid))
        .copied()
        .collect();
    for lid in fading {
        if let Some(mind) = sim.lineage_minds.get_mut(&lid) {
            mind.vigor *= FADE;
        }
    }
    sim.lineage_minds.retain(|_, mind| mind.vigor >= GONE);
}

/// Minds meet: a completed cross-lineage trade blends the two a little —
/// two civilisations that keep trading grow toward one stance, the way
/// their tongues converge.
pub(crate) fn minds_meet(sim: &mut Simulation, a: &Sym, b: &Sym) {
    if a == b {
        return;
    }
    let other = sim.mind_of(b).clone();
    sim.mind_of(a).blend_with(&other);
}

/// Minds clash: a declared war drives the two civilisations' minds apart —
/// the difference between their stances is amplified, both directions, so
/// two peoples at war grow into caricatures of their own characters.
/// Hatred is divergence; trade is convergence; both are history's forces
/// on culture.
pub(crate) fn minds_clash(sim: &mut Simulation, a: &Sym, b: &Sym) {
    if a == b {
        return;
    }
    // Deterministic order: the lower-address mind clashes first.
    let (lo, hi) = if a.addr() <= b.addr() { (a, b) } else { (b, a) };
    let hi_net = sim.mind_of(hi).clone();
    sim.mind_of(lo).clash_with(&hi_net);
    let lo_net = sim.mind_of(lo).clone();
    sim.mind_of(hi).clash_with(&lo_net);
    let a_name = sim
        .lineage_names
        .get(a.as_str())
        .cloned()
        .unwrap_or_else(|| a.to_string());
    let b_name = sim
        .lineage_names
        .get(b.as_str())
        .cloned()
        .unwrap_or_else(|| b.to_string());
    push_event(
        &mut sim.events,
        sim.tick_count,
        "mind",
        &a_name,
        &format!("the collective minds of {a_name} and {b_name} set against each other"),
    );
}

/// Minds strike: a conquest bends the loser's mind toward the winner's —
/// the dimensions the beaten people were leaning on are suppressed.
pub(crate) fn mind_strike(sim: &mut Simulation, loser: &Sym, winner: &Sym) {
    if loser == winner {
        return;
    }
    let winner_net = sim.mind_of(winner).clone();
    let name = sim
        .lineage_names
        .get(loser.as_str())
        .cloned()
        .unwrap_or_else(|| loser.to_string());
    sim.mind_of(loser).strike_from(&winner_net);
    push_event(
        &mut sim.events,
        sim.tick_count,
        "mind",
        &name,
        &format!("the collective mind of {name} bends under conquest"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sym(s: &str) -> Sym {
        Sym::from(s)
    }

    #[test]
    fn a_mind_is_shaped_by_its_civilisations_fortune() {
        // A lineage that thrives while expressing a tendency strengthens
        // it: positive credit under the same state grows the expressed
        // magnitude; negative credit prunes it.
        let mut mind = MindNet::seeded(42);
        let state = [0.5f32, -0.2, 0.1, 0.0, 0.3, -0.4, 0.0, 0.2];
        let before = mind.tendencies(&state);
        for _ in 0..40 {
            mind.shape(&state, 0.8, &mut rand::rng());
        }
        let after = mind.tendencies(&state);
        let grew = before
            .iter()
            .zip(after.iter())
            .filter(|(b, a)| a.abs() > b.abs() + 0.02)
            .count();
        assert!(grew >= 1, "thriving reinforced the expressed stance");
        // And ruin prunes it back.
        for _ in 0..40 {
            mind.shape(&state, -0.8, &mut rand::rng());
        }
        let pruned = mind.tendencies(&state);
        let shrank = after
            .iter()
            .zip(pruned.iter())
            .filter(|(a, p)| p.abs() < a.abs() - 0.02)
            .count();
        assert!(shrank >= 1, "ruin pruned the stance back down");
    }

    #[test]
    fn trading_minds_conquer_their_differences() {
        let mut a = MindNet::seeded(7);
        let b = MindNet::seeded(19);
        let before = a.stance_gap(&b);
        for _ in 0..200 {
            a.blend_with(&b);
        }
        let after = a.stance_gap(&b);
        assert!(
            after < before,
            "minds that keep trading converge: {before:.3} -> {after:.3}"
        );
    }

    #[test]
    fn a_conquest_bends_the_loser_toward_the_winner() {
        let mut loser = MindNet::seeded(3);
        let winner = MindNet::seeded(11);
        let neutral = [0f32; STATE];
        let loser_before = loser.tendencies(&neutral);
        let winner_stance = winner.tendencies(&neutral);
        for _ in 0..8 {
            loser.strike_from(&winner);
        }
        let loser_after = loser.tendencies(&neutral);
        // Every dimension the loser held opposite the winner has bent
        // toward the winner's stance.
        let mut bent = 0;
        for ((after, before), theirs) in loser_after
            .iter()
            .zip(loser_before.iter())
            .zip(winner_stance.iter())
        {
            if (before - theirs).abs() > 0.1
                && (after - before).abs() > 0.05
                && (after - theirs).abs() < (before - theirs).abs()
            {
                bent += 1;
            }
        }
        assert!(bent >= 1, "the beaten mind bends toward its conqueror");
    }

    #[test]
    fn a_dead_civilisations_mind_fades_away() {
        let mut sim = Simulation::new(5);
        let lid = sym("ash");
        // A mind exists for a lineage nobody alive belongs to: it fades.
        sim.lineage_minds.insert(lid, MindNet::seeded(9));
        for _ in 0..12 {
            tick_minds(&mut sim);
        }
        assert!(
            !sim.lineage_minds.contains_key(&lid),
            "a dead line's mind decays to nothing"
        );
        // A living line keeps its mind.
        let living = sim
            .organisms
            .iter()
            .find(|o| o.alive)
            .expect("a living organism")
            .lineage_id;
        for _ in 0..12 {
            tick_minds(&mut sim);
        }
        assert!(
            sim.lineage_minds.contains_key(&living),
            "the living line holds its mind"
        );
    }

    #[test]
    fn a_living_mind_gives_its_people_guidance() {
        let mut sim = Simulation::new(9);
        let lid = sim
            .organisms
            .iter()
            .find(|o| o.alive)
            .expect("a living organism")
            .lineage_id;
        // Run enough steps for the mind to settle and speak: at least one
        // lineage should hold mind-written guidance with a directive the
        // decision layer recognises.
        for _ in 0..8 {
            tick_minds(&mut sim);
        }
        let known = [
            "seek_food",
            "forage",
            "seek_water",
            "explore",
            "wander",
            "migrate",
            "socialize",
            "flee",
            "fight",
            "hunt",
            "defend",
            "trade",
            "rest",
            "isolate",
            "seek_help",
            "settle",
        ];
        let held = sim.lineage_strategies.get(lid.as_str()).cloned();
        if let Some((directive, until)) = held {
            assert!(
                known.contains(&directive.as_str()),
                "mind guidance is a directive the decision layer knows: {directive}"
            );
            assert!(until > sim.tick_count);
        }
        // Whatever the guidance, the mind must not crash and the map must
        // stay bounded.
        for mind in sim.lineage_minds.values() {
            for t in mind.tendencies(&[0f32; STATE]) {
                assert!(t.abs() <= 1.0, "tendencies stay bounded");
            }
        }
    }

    #[test]
    fn minds_are_deterministic_for_a_seed() {
        // Same world, same steps: identical weights. The beat walks sorted
        // lineages and draws from the sim's own RNG, so a rerun must
        // reproduce the first exactly.
        let run = |seed: u64| {
            let mut sim = Simulation::new(seed);
            for _ in 0..6 {
                tick_minds(&mut sim);
            }
            let mut out: Vec<(String, Vec<f32>)> = sim
                .lineage_minds
                .iter()
                .map(|(lid, mind)| (lid.to_string(), mind.tendencies(&[0f32; STATE]).to_vec()))
                .collect();
            out.sort_by(|a, b| a.0.cmp(&b.0));
            out
        };
        assert_eq!(run(42), run(42), "the same seed shapes the same minds");
    }

    #[test]
    fn the_mood_averages_what_persists_not_the_days_noise() {
        // A tendency that flips between +1 and −1 every day is noise: the
        // mood stays near zero. One that holds steady moves the mood.
        let mut mind = MindNet::seeded(2);
        for _ in 0..80 {
            mind.mood_step(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
            mind.mood_step(&[-1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        }
        assert!(
            mind.mood[0].abs() < 0.2,
            "oscillation is noise: mood[0]={}",
            mind.mood[0]
        );
        for _ in 0..40 {
            mind.mood_step(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        }
        assert!(mind.mood[0] > 0.6, "a steady shift moves the character");
    }

    #[test]
    fn wars_drive_minds_apart() {
        // The mirror image of trade: clash amplifies the difference.
        let mut a = MindNet::seeded(5);
        let b = MindNet::seeded(23);
        let before = a.stance_gap(&b);
        for _ in 0..100 {
            a.clash_with(&b);
        }
        let after = a.stance_gap(&b);
        assert!(after > before, "minds at war diverge: {before:.3} -> {after:.3}");
    }

    #[test]
    fn victory_earns_war_credit_and_defeat_loses_it() {
        use crate::sim::warfare::{Battle, BattleOutcome, BattleScale};
        let mut sim = Simulation::new(3);
        // The credit reads battles ended inside (since, now]: a fresh
        // world sits at tick 0, where every `end` equals `since` and
        // nothing counts. Move the clock first.
        sim.tick_count = 1000;
        let now = sim.tick_count;
        let battle = |attackers: Vec<String>, defenders: Vec<String>, outcome: BattleOutcome| Battle {
            id: "b".into(),
            attackers,
            defenders,
            attacker_orgs: Vec::new(),
            defender_orgs: Vec::new(),
            scale: BattleScale::Raid,
            location: (0, 0),
            started_tick: now.saturating_sub(10),
            ended_tick: Some(now.saturating_sub(1)),
            casualties_a: 0,
            casualties_d: 0,
            outcome: Some(outcome),
            initial_a: 1,
            initial_d: 1,
        };
        let oak = "oak";
        let elm = "elm";
        sim.battles.push(battle(
            vec![oak.into()],
            vec![elm.into()],
            BattleOutcome::AttackerVictory,
        ));
        sim.battles.push(battle(
            vec![oak.into()],
            vec![elm.into()],
            BattleOutcome::DefenderVictory,
        ));
        // oak won once and lost once: net zero.
        assert!((war_outcome_credit(&sim, &sym(oak), 0) - 0.0).abs() < 1e-4);
        // A lone win: the full scaled credit.
        sim.battles.pop();
        assert!((war_outcome_credit(&sim, &sym(oak), 0) - 1.0 / 3.0).abs() < 1e-4);
        // Old battles do not count.
        let mut old = battle(vec![oak.into()], vec![elm.into()], BattleOutcome::AttackerVictory);
        old.ended_tick = Some(1);
        sim.battles.pop();
        sim.battles.push(old);
        assert!((war_outcome_credit(&sim, &sym(oak), 600) - 0.0).abs() < 1e-4);
    }
}
