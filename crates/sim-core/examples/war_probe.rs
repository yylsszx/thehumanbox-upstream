//! War diagnostics: one CSV row per simulated day.
//!
//! Measures whether war is something people *do* or something that
//! happens to a list of names:
//!
//! * `active` — battles being fought right now
//! * `ended` — battles resolved so far
//! * `phantom` — resolved battles where NEITHER side lost anyone: a war
//!   that was all ledger and no blood (a battle nobody attended)
//! * `deaths` — combat deaths so far (the history counter)
//! * for the battles still running, over their whole roster:
//!   `roster` people enrolled, `here25` / `here6` how many stand within
//!   the old 25-tile "at battle" ring and within a real melee ring of
//!   6 tiles, and `avg_d` the average Chebyshev distance from the field.
//!
//! Usage: `cargo run -p sim-core --example war_probe -- <seed> <days>`
use sim_core::sim::config::DAY_LENGTH;
use sim_core::sim::simulation::Simulation;
use std::collections::HashMap;

fn main() {
    let mut args = std::env::args().skip(1);
    let seed: u64 = args.next().unwrap().parse().unwrap();
    let days: u64 = args.next().unwrap().parse().unwrap();
    let mut sim = Simulation::new(seed);
    sim.use_adaptive_population();

    let mut ended = 0usize;
    let mut phantom = 0usize;
    println!("day,alive,active,ended,phantom,deaths,roster,here25,here6,avg_d");
    for day in 0..=days {
        if day != 0 {
            sim.tick_n(DAY_LENGTH as u32);
        }
        let index: HashMap<&str, (f32, f32)> = sim
            .organisms
            .iter()
            .map(|o| (o.id.as_str(), (o.x, o.y)))
            .collect();
        let active: Vec<&sim_core::sim::warfare::Battle> =
            sim.battles.iter().filter(|b| b.ended_tick.is_none()).collect();
        let newly_ended: usize = sim
            .battles
            .iter()
            .filter(|b| {
                b.ended_tick.is_some() && b.ended_tick.unwrap() > sim.tick_count.saturating_sub(DAY_LENGTH)
            })
            .count();
        let newly_phantom: usize = sim
            .battles
            .iter()
            .filter(|b| {
                b.ended_tick.is_some()
                    && b.ended_tick.unwrap() > sim.tick_count.saturating_sub(DAY_LENGTH)
                    && b.casualties_a + b.casualties_d == 0
            })
            .count();
        ended += newly_ended;
        phantom += newly_phantom;

        let mut roster = 0usize;
        let mut here25 = 0usize;
        let mut here6 = 0usize;
        let mut dist_sum = 0u64;
        let mut dist_n = 0usize;
        for b in &active {
            for id in b.attacker_orgs.iter().chain(b.defender_orgs.iter()) {
                let Some(&(x, y)) = index.get(id.as_str()) else {
                    continue;
                };
                roster += 1;
                let d = (x as i32 - b.location.0)
                    .abs()
                    .max((y as i32 - b.location.1).abs()) as u64;
                dist_sum += d;
                dist_n += 1;
                if d <= 25 {
                    here25 += 1;
                }
                if d <= 6 {
                    here6 += 1;
                }
            }
        }
        let alive = sim.organisms.iter().filter(|o| o.alive).count();
        let avg_d = if dist_n > 0 {
            dist_sum as f64 / dist_n as f64
        } else {
            0.0
        };
        println!(
            "{day},{alive},{},{},{},{},{},{},{},{:.1}",
            active.len(),
            ended,
            phantom,
            sim.history.deaths_combat,
            roster,
            here25,
            here6,
            avg_d
        );
    }
}
