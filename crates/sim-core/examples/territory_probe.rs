//! Territory display diagnostics: one CSV row per simulated day.
//!
//! Measures the shape of the `territory` layer as a player sees it:
//!
//! * `claimed` — total tiles across all lineage claim sets
//! * `contested` — tiles inside 2+ claim sets (the white pulse layer)
//! * `ghost` — tiles claimed by lineages with no living member
//! * `components` — 4-connected components across all claims
//! * `largest` — share of claimed tiles in the largest component
//! * `churn` — share of yesterday's tile-to-lineage assignment that no longer holds
//! * `cap_hits` — lineages at the 400-tile cap
//! * `blds`/`blds_in` — own operational buildings, and how many sit inside
//!   (or 8-adjacent to) the owner's claim: house distribution vs borders
//! * `farms`/`farms_in` — same for farm plots
//! * `pop_in` — members whose current tile is inside (or 8-adjacent to) own land
//! * `battles`/`fronts` — active battles, and how many sit on either side's
//!   claimed land: war happening at the drawn border, not in the wild
//!
//! Usage: `cargo run -p sim-core --example territory_probe -- <seed> <days>`
use sim_core::sim::config::DAY_LENGTH;
use sim_core::sim::simulation::Simulation;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

fn components(tiles: &HashSet<(i32, i32)>) -> (usize, usize) {
    let mut seen: HashSet<(i32, i32)> = HashSet::new();
    let mut count = 0usize;
    let mut largest = 0usize;
    for &start in tiles {
        if seen.contains(&start) {
            continue;
        }
        count += 1;
        let mut size = 0usize;
        let mut queue = VecDeque::new();
        queue.push_back(start);
        seen.insert(start);
        while let Some((x, y)) = queue.pop_front() {
            size += 1;
            for (dx, dy) in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
                let n = (x + dx, y + dy);
                if tiles.contains(&n) && seen.insert(n) {
                    queue.push_back(n);
                }
            }
        }
        largest = largest.max(size);
    }
    (count, largest)
}

/// The tile, or any 8-neighbour of it, is inside the set.
fn near(tiles: &HashSet<(i32, i32)>, (x, y): (i32, i32)) -> bool {
    for dy in -1..=1 {
        for dx in -1..=1 {
            if tiles.contains(&(x + dx, y + dy)) {
                return true;
            }
        }
    }
    false
}

fn probe(sim: &Simulation, previous: &Option<HashMap<(i32, i32), String>>) -> String {
    let mut alive: HashMap<&str, usize> = HashMap::new();
    for o in sim.organisms.iter().filter(|o| o.alive) {
        *alive.entry(o.lineage_id.as_str()).or_default() += 1;
    }

    // tile -> every claiming lineage (the frame's "claimed"/"contested" view)
    let mut owners: HashMap<(i32, i32), Vec<&str>> = HashMap::new();
    let mut per_lineage: BTreeMap<&str, HashSet<(i32, i32)>> = BTreeMap::new();
    let mut ghost = 0usize;
    let mut cap_hits = 0usize;
    for (lid, tiles) in sim.territory.iter() {
        let living = *alive.get(lid.as_str()).unwrap_or(&0);
        if living == 0 {
            ghost += tiles.len();
        }
        if tiles.len() >= 400 {
            cap_hits += 1;
        }
        let set: HashSet<(i32, i32)> = tiles.iter().copied().collect();
        per_lineage.insert(lid.as_str(), set.clone());
        for &t in tiles.iter() {
            owners.entry(t).or_default().push(lid.as_str());
        }
    }
    let contested = owners.values().filter(|o| o.len() >= 2).count();
    let claimed: usize = per_lineage.values().map(|s| s.len()).sum();
    let claimed = claimed.max(ghost);

    let mut tile_owner: HashMap<(i32, i32), &str> = HashMap::new();
    for (t, o) in &owners {
        tile_owner.insert(*t, o[0]); // first claimer; churn only needs a stable pick
    }
    let churn = match previous {
        None => 0.0,
        Some(prev) => {
            let both = prev
                .iter()
                .filter(|(t, l)| tile_owner.get(t) == Some(&l.as_str()))
                .count();
            let denom = prev.len().max(tile_owner.len()).max(1);
            1.0 - both as f64 / denom as f64
        }
    };

    let mut all_components = 0usize;
    let mut all_tiles = 0usize;
    let mut largest = 0usize;
    for set in per_lineage.values() {
        let (c, l) = components(set);
        all_components += c;
        all_tiles += set.len();
        largest = largest.max(l);
    }
    let largest_frac = if all_tiles > 0 {
        largest as f64 / all_tiles as f64
    } else {
        0.0
    };

    // House distribution vs borders: own operational buildings on own land.
    let mut blds = 0usize;
    let mut blds_in = 0usize;
    for b in sim.buildings.iter() {
        if !b.is_operational() {
            continue;
        }
        let Some(owner) = &b.owner_lineage else {
            continue;
        };
        if !alive.contains_key(owner.as_str()) {
            continue;
        }
        blds += 1;
        if per_lineage
            .get(owner.as_str())
            .is_some_and(|set| near(set, (b.x, b.y)))
        {
            blds_in += 1;
        }
    }
    // Farm plots on the owner's land.
    let mut farms = 0usize;
    let mut farms_in = 0usize;
    for f in sim.farms.iter() {
        if !alive.contains_key(f.owner_lineage.as_str()) {
            continue;
        }
        farms += 1;
        if per_lineage
            .get(f.owner_lineage.as_str())
            .is_some_and(|set| near(set, (f.x, f.y)))
        {
            farms_in += 1;
        }
    }
    // Population activity: where members actually stand right now.
    let mut pop = 0usize;
    let mut pop_in = 0usize;
    for o in sim.organisms.iter().filter(|o| o.alive) {
        pop += 1;
        if per_lineage
            .get(o.lineage_id.as_str())
            .is_some_and(|set| near(set, (o.x as i32, o.y as i32)))
        {
            pop_in += 1;
        }
    }
    // War at the border: active battles sitting on a side's claimed land.
    let mut battles = 0usize;
    let mut fronts = 0usize;
    for b in sim.battles.iter() {
        if b.ended_tick.is_some() {
            continue;
        }
        battles += 1;
        let on_side = |lid: &String| {
            per_lineage
                .get(lid.as_str())
                .is_some_and(|set| near(set, b.location))
        };
        if b.attackers.iter().any(on_side) || b.defenders.iter().any(on_side) {
            fronts += 1;
        }
    }

    let lineages: Vec<String> = per_lineage
        .iter()
        .map(|(l, s)| format!("{}:{}", l, s.len()))
        .collect();
    format!(
        "{},{},{},{},{},{},{},{:.3},{:.3},{},{},{},{},{},{:.3},{},{},{},{}",
        alive.values().sum::<usize>(),
        alive.len(),
        claimed,
        contested,
        ghost,
        owners.len(),
        all_components,
        largest_frac,
        churn,
        cap_hits,
        all_tiles,
        blds,
        blds_in,
        farms,
        farms_in,
        pop_in as f64 / pop.max(1) as f64,
        battles,
        fronts,
        lineages.join(" ")
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let seed: u64 = args.next().unwrap().parse().unwrap();
    let days: u64 = args.next().unwrap().parse().unwrap();
    let mut sim = Simulation::new(seed);
    sim.use_adaptive_population();
    let mut previous: Option<HashMap<(i32, i32), String>> = None;
    println!(
        "day,alive,lineages,claimed,contested,ghost,tiles_once,components,largest,churn,cap_hits,total,blds,blds_in,farms,farms_in,pop_in,battles,fronts,per_lineage"
    );
    for day in 0..=days {
        if day != 0 {
            sim.tick_n(DAY_LENGTH as u32);
        }
        let row = probe(&sim, &previous);
        let mut tile_owner: HashMap<(i32, i32), String> = HashMap::new();
        for (lid, tiles) in sim.territory.iter() {
            for &t in tiles.iter() {
                tile_owner
                    .entry(t)
                    .or_insert_with(|| lid.to_string())
                    .clone_from(&lid.to_string());
            }
        }
        previous = Some(tile_owner);
        println!("{day},{row}");
    }
}
