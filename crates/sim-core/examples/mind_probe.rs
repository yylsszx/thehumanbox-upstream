//! Collective mind diagnostics: one CSV row per simulated day.
//!
//! Calibration columns (the long-horizon training's scoreboard):
//!
//! * `minds` — civilisations with a living mind
//! * `sep` — **differentiation**: mean pairwise stance distance between all
//!   minds (do civilisations' characters actually diverge, or is the world
//!   one grey average?)
//! * `flips` — **persistence**: guidance directives that changed since
//!   yesterday across all civilisations (a national character should not
//!   change its mind every day)
//! * `infl` — **influence**: the mean war-tendency of the civilisations
//!   that fought a battle yesterday, minus that of those that did not (a
//!   warlike mind must actually make its people fight more)
//! * the lead civilisation's tendencies and guidance, for watching one
//!   character drift over generations
//!
//! Usage: `cargo run -p sim-core --release --example mind_probe -- <seed> <days>`
use sim_core::sim::config::DAY_LENGTH;
use sim_core::sim::simulation::Simulation;
use std::collections::{BTreeMap, HashMap};

fn main() {
    let mut args = std::env::args().skip(1);
    let seed: u64 = args.next().unwrap().parse().unwrap();
    let days: u64 = args.next().unwrap().parse().unwrap();
    let mut sim = Simulation::new(seed);
    sim.use_adaptive_population();
    let mut prev_guidance: HashMap<String, String> = HashMap::new();
    println!("day,alive,minds,guided,sep,flips,infl,war,trade,roam,unity,care,diligence,pop,guidance");
    for day in 0..=days {
        if day != 0 {
            sim.tick_n(DAY_LENGTH as u32);
        }
        let alive: BTreeMap<String, usize> = {
            let mut m = BTreeMap::new();
            for o in sim.organisms.iter().filter(|o| o.alive) {
                *m.entry(o.lineage_id.to_string()).or_insert(0) += 1;
            }
            m
        };
        let minds = sim.lineage_minds.len();
        let guided = sim
            .lineage_strategies
            .iter()
            .filter(|(_, (_, until))| *until > sim.tick_count)
            .count();
        // Differentiation: mean pairwise stance distance across all minds.
        let stances: Vec<[f32; 6]> = sim
            .lineage_minds
            .values()
            .map(|m| m.tendencies(&[0f32; 8]))
            .collect();
        let mut sep = 0f32;
        let mut pairs = 0usize;
        for i in 0..stances.len() {
            for j in (i + 1)..stances.len() {
                let d: f32 = stances[i]
                    .iter()
                    .zip(stances[j].iter())
                    .map(|(x, y)| (x - y).abs())
                    .sum();
                sep += d;
                pairs += 1;
            }
        }
        if pairs > 0 {
            sep /= pairs as f32;
        }
        // Persistence: how many civilisations changed their guidance since
        // yesterday.
        let now_guidance: HashMap<String, String> = sim
            .lineage_strategies
            .iter()
            .filter(|(_, (_, until))| *until > sim.tick_count)
            .map(|(lid, (d, _))| (lid.clone(), d.clone()))
            .collect();
        let flips = now_guidance
            .iter()
            .filter(|(lid, d)| prev_guidance.get(lid.as_str()).is_some_and(|p| p != *d))
            .count();
        prev_guidance = now_guidance;
        // Influence: war-tendency of yesterday's aggressors vs the rest —
        // the civilisations that started a fight, which is what a warlike
        // mind should actually cause (defenders are whoever got attacked).
        let since = sim.tick_count.saturating_sub(DAY_LENGTH);
        let mut aggressors: Vec<String> = Vec::new();
        for b in sim.battles.iter() {
            match b.ended_tick {
                Some(end) if end > since && end <= sim.tick_count => {}
                _ => continue,
            }
            aggressors.extend(b.attackers.iter().cloned());
        }
        // The war value that matters is the MOOD — the slow average the
        // raid threshold actually reads (see `warfare::spawning`), not the
        // day's instantaneous tendency.
        let war_of = |lid: &str| sim.lineage_minds.get(lid).map(|m| m.mood[0]);
        let fought: Vec<f32> = aggressors.iter().filter_map(|l| war_of(l.as_str())).collect();
        let at_rest: Vec<f32> = sim
            .lineage_minds
            .keys()
            .filter(|l| !aggressors.contains(&l.to_string()))
            .filter_map(|l| war_of(l.as_str()))
            .collect();
        let infl = if !fought.is_empty() && !at_rest.is_empty() {
            let f = fought.iter().sum::<f32>() / fought.len() as f32;
            let r = at_rest.iter().sum::<f32>() / at_rest.len() as f32;
            f - r
        } else {
            0.0
        };
        // The largest lineage's mind as the representative reading.
        let (lead_lid, lead_pop) = alive
            .iter()
            .max_by_key(|(_, n)| **n)
            .map(|(k, v)| (k.clone(), *v))
            .unwrap_or_default();
        let row = sim
            .lineage_minds
            .get(lead_lid.as_str())
            .map(|mind| {
                let neutral = [0f32; 8];
                let t = mind.tendencies(&neutral);
                format!(
                    "{:.3},{:.3},{:.3},{:.3},{:.3},{:.3}",
                    t[0], t[1], t[2], t[3], t[4], t[5]
                )
            })
            .unwrap_or_else(|| "0,0,0,0,0,0".into());
        let guidance = sim
            .lineage_strategies
            .get(lead_lid.as_str())
            .map(|(g, _)| g.clone())
            .unwrap_or_default();
        let body_count = alive.values().sum::<usize>();
        println!(
            "{day},{body_count},{minds},{guided},{:.3},{flips},{:.3},{row},{lead_pop},\"{guidance}\"",
            sep, infl
        );
    }
}
