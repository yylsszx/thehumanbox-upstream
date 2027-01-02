use super::aggressor::{aggressor, Neighbour};
use super::*;

pub fn scale_for_participants(n: usize) -> BattleScale {
    if n >= BattleScale::War.min_participants() {
        BattleScale::War
    } else if n >= BattleScale::Battle.min_participants() {
        BattleScale::Battle
    } else if n >= BattleScale::Siege.min_participants() {
        BattleScale::Siege
    } else if n >= BattleScale::Raid.min_participants() {
        BattleScale::Raid
    } else {
        BattleScale::Skirmish
    }
}

/// A battle lasts as long as it takes its sides to reach the field and
/// settle it — a day of marching and fighting (600 ticks is one day; the
/// extra fifth is the fight after the walk). It was 200, a third of a
/// day: a warband sixty tiles out was still on the road when its battle
/// resolved without it, which is why wars used to read as a ledger of
/// names instead of people at a front.
pub const MAX_BATTLE_TICKS: u64 = 720;
pub const STRENGTH_BREAK_FRAC: f32 = 0.30;
pub const RAID_CHECK_INTERVAL: u64 = 240;
pub const RAID_ATTITUDE_THRESHOLD: f32 = -0.45;

/// The raid bar a civilisation with this war mood needs an enemy's
/// attitude to be under: a warlike collective mind (mood +1) tolerates a
/// warmer enemy before raiding; a peaceful one (mood −1) needs a colder
/// grudge first. The mind's one direct lever on going to war.
pub(crate) fn raid_bar(war_mood: f32) -> f32 {
    RAID_ATTITUDE_THRESHOLD + war_mood * 0.1
}

/// How a tribe as a whole feels about each other tribe: the mean of its living
/// members' attitudes, with someone who has no opinion counting as neutral.
/// Before, the first member in the list spoke for everyone, so a single
/// person's grudge could send the whole tribe raiding.
pub fn tribe_mood(
    organisms: &[crate::organism::organism::Organism],
    members: &[usize],
) -> std::collections::BTreeMap<crate::intern::Sym, f32> {
    let mut sums: crate::hashing::FxHashMap<usize, (crate::intern::Sym, f32)> = Default::default();
    let alive: Vec<&crate::organism::organism::Organism> = members
        .iter()
        .map(|&i| &organisms[i])
        .filter(|o| o.alive)
        .collect();
    for o in &alive {
        for (lid, &att) in &o.lineage_attitudes {
            sums.entry(lid.addr()).or_insert((*lid, 0.0)).1 += att;
        }
    }
    let n = alive.len().max(1) as f32;
    sums.into_values().map(|(lid, v)| (lid, v / n)).collect()
}
pub const RAID_MIN_POP: usize = 8;

#[allow(clippy::too_many_arguments)]
pub fn try_spawn_raids(
    tick: u64,
    rng: &mut rand_chacha::ChaCha8Rng,
    organisms: &[crate::organism::organism::Organism],
    territory: &HashMap<crate::intern::Sym, HashSet<(i32, i32)>>,
    treaties: &[Treaty],
    active_battles: &[Battle],
    events: &mut std::collections::VecDeque<crate::sim::simulation::Event>,
    minds: &WarMinds<'_>,
    reasons: &mut Vec<(String, CasusBelli)>,
    war_moods: &HashMap<String, f32>,
) -> Vec<Battle> {
    use rand::RngExt;
    let mut out = Vec::new();
    if !crate::sim::beat::falls(tick, RAID_CHECK_INTERVAL) {
        return out;
    }

    let mut pop_per_lineage: HashMap<String, Vec<usize>> = HashMap::default();
    for (i, o) in organisms.iter().enumerate() {
        if !o.alive {
            continue;
        }
        pop_per_lineage
            .entry(o.lineage_id.to_string())
            .or_default()
            .push(i);
    }

    let mut already_engaged: HashSet<String> = HashSet::default();
    for b in active_battles {
        if b.ended_tick.is_some() {
            continue;
        }
        for l in b.attackers.iter().chain(b.defenders.iter()) {
            already_engaged.insert(l.clone());
        }
    }
    already_engaged.extend(minds.at_war.iter().cloned());

    // Sorted: the loop below draws from `rng` per lineage, so HashMap order
    // decided the raid outcome and shifted the shared RNG stream.
    let mut lineage_ids: Vec<String> = pop_per_lineage.keys().cloned().collect();
    lineage_ids.sort();
    for a_lid in &lineage_ids {
        let a_pop = pop_per_lineage.get(a_lid).map(|v| v.len()).unwrap_or(0);
        if a_pop < RAID_MIN_POP {
            continue;
        }
        if already_engaged.contains(a_lid) {
            continue;
        }

        let mood = tribe_mood(organisms, &pop_per_lineage[a_lid]);
        let mut known: std::collections::BTreeSet<&str> =
            mood.keys().map(crate::intern::Sym::as_str).collect();
        known.extend(minds.relations.others_of(a_lid));
        let mut candidates: Vec<(String, f32, CasusBelli)> = known
            .into_iter()
            .map(|lid| {
                (
                    lid,
                    minds.opinion(a_lid, lid, mood.get(lid).copied().unwrap_or(0.0)),
                )
            })
            .filter(|(lid, att)| {
                // A warlike collective mind widens its people's appetite:
                // the raid bar moves with the mood (see
                // `civ::society::mindnet` — the mind's one direct lever on
                // the decision to go to war, matched by the war credit it
                // earns from victories).
                *att <= raid_bar(war_moods.get(a_lid).copied().unwrap_or(0.0))
                    && pop_per_lineage.get(*lid).map(|v| v.len()).unwrap_or(0) >= RAID_MIN_POP
                    && !already_engaged.contains(*lid)
                    && !has_active_treaty(treaties, a_lid, lid, tick)
                    && *lid != a_lid
                    && !minds.same_side(a_lid, lid)
            })
            .filter_map(|(lid, att)| {
                minds
                    .casus(a_lid, lid, false)
                    .map(|why| (lid.to_string(), att, why))
            })
            .collect();
        if candidates.is_empty() {
            continue;
        }

        // `lineage_attitudes` is a std `HashMap`, so equal attitudes (very
        // common once values saturate) were tie-broken by per-process hash
        // order — i.e. the raid target changed run to run. Break ties on the
        // lineage id so the choice is reproducible.
        candidates.sort_by(|x, y| {
            x.1.partial_cmp(&y.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| x.0.cmp(&y.0))
        });
        let (b_lid, _, why) = candidates.remove(0);

        if rng.random::<f32>() > 0.35 {
            continue;
        }

        let a_centroid = lineage_centroid(organisms, a_lid);
        let b_centroid = lineage_centroid(organisms, &b_lid);
        // Where the fight happens: at the drawn border when the two claims
        // touch — the frontier tile nearest the attacker — so the war and
        // the map agree on where the line is. Tribes with no shared border
        // (or none at all) still meet halfway, as before.
        let loc = battle_ground(territory, a_lid.as_str(), a_centroid, &b_lid, b_centroid);

        let n_per_side = 3 + (rng.random::<u32>() % 3) as usize;
        let attacker_orgs = pick_combatants(organisms, &pop_per_lineage, a_lid, n_per_side, loc, rng);
        let defender_orgs = pick_combatants(organisms, &pop_per_lineage, &b_lid, n_per_side, loc, rng);
        if attacker_orgs.is_empty() || defender_orgs.is_empty() {
            continue;
        }

        let id = format!("battle_{}_{}_{}", tick, a_lid, b_lid);
        let initial_a = attacker_orgs.len() as u32;
        let initial_d = defender_orgs.len() as u32;
        let battle = Battle {
            id: id.clone(),
            attackers: vec![a_lid.clone()],
            defenders: vec![b_lid.clone()],
            attacker_orgs,
            defender_orgs,
            scale: BattleScale::Raid,
            location: loc,
            started_tick: tick,
            ended_tick: None,
            casualties_a: 0,
            casualties_d: 0,
            outcome: None,
            initial_a,
            initial_d,
        };
        already_engaged.insert(a_lid.clone());
        already_engaged.insert(b_lid.clone());
        reasons.push((id.clone(), why));
        push_event(
            events,
            tick,
            "raid_started",
            a_lid,
            &format!("raid against {} at ({},{})", b_lid, loc.0, loc.1),
        );
        push_event(
            events,
            tick,
            "battle_began",
            &id,
            &format!("{} attacks {} ({})", a_lid, b_lid, BattleScale::Raid.name()),
        );
        out.push(battle);
    }
    out
}

pub const BORDER_WAR_CHECK_INTERVAL: u64 = 480;
pub const BORDER_WAR_ATTITUDE_THRESHOLD: f32 = -0.20;
pub const BORDER_WAR_MIN_POP: usize = 18;
pub const BORDER_WAR_BORDER_OVERLAP_MIN: usize = 6;

pub fn try_spawn_border_wars(
    tick: u64,
    rng: &mut rand_chacha::ChaCha8Rng,
    organisms: &[crate::organism::organism::Organism],
    territory: &HashMap<crate::intern::Sym, HashSet<(i32, i32)>>,
    treaties: &[Treaty],
    active_battles: &[Battle],
    events: &mut std::collections::VecDeque<crate::sim::simulation::Event>,
    minds: &WarMinds<'_>,
    reasons: &mut Vec<(String, CasusBelli)>,
) -> Vec<Battle> {
    use rand::RngExt;
    let mut out = Vec::new();
    if tick == 0 || !crate::sim::beat::falls(tick, BORDER_WAR_CHECK_INTERVAL) {
        return out;
    }

    let mut pop_per_lineage: HashMap<String, Vec<usize>> = HashMap::default();
    for (i, o) in organisms.iter().enumerate() {
        if !o.alive {
            continue;
        }
        pop_per_lineage
            .entry(o.lineage_id.to_string())
            .or_default()
            .push(i);
    }

    let mut already_engaged: HashSet<String> = HashSet::default();
    for b in active_battles {
        if b.ended_tick.is_some() {
            continue;
        }
        for l in b.attackers.iter().chain(b.defenders.iter()) {
            already_engaged.insert(l.clone());
        }
    }
    already_engaged.extend(minds.at_war.iter().cloned());

    // Sorted: the pair loop draws from `rng` and `break`s after the first
    // match, so HashMap order decided which pair went to war.
    let mut lineages: Vec<&String> = pop_per_lineage.keys().collect();
    lineages.sort();
    let moods: std::collections::BTreeMap<&str, _> = lineages
        .iter()
        .filter(|l| pop_per_lineage[**l].len() >= BORDER_WAR_MIN_POP)
        .map(|l| (l.as_str(), tribe_mood(organisms, &pop_per_lineage[*l])))
        .collect();
    let mood = |of: &str, to: &str| moods.get(of).and_then(|m| m.get(to)).copied().unwrap_or(0.0);
    for i in 0..lineages.len() {
        let a_lid = lineages[i];
        let a_pop = pop_per_lineage.get(a_lid).map(|v| v.len()).unwrap_or(0);
        if a_pop < BORDER_WAR_MIN_POP || already_engaged.contains(a_lid) {
            continue;
        }
        let Some(a_terr) = territory.get(a_lid.as_str()) else {
            continue;
        };
        if a_terr.is_empty() {
            continue;
        }
        for j in (i + 1)..lineages.len() {
            let b_lid = lineages[j];
            if already_engaged.contains(b_lid) {
                continue;
            }
            if has_active_treaty(treaties, a_lid, b_lid, tick) {
                continue;
            }
            let b_pop = pop_per_lineage.get(b_lid).map(|v| v.len()).unwrap_or(0);
            if b_pop < BORDER_WAR_MIN_POP {
                continue;
            }
            let Some(b_terr) = territory.get(b_lid.as_str()) else {
                continue;
            };
            if b_terr.is_empty() {
                continue;
            }
            if minds.same_side(a_lid, b_lid) {
                continue;
            }
            let a_side = Neighbour {
                lineage: a_lid,
                mood: mood(a_lid, b_lid),
                pop: a_pop,
            };
            let b_side = Neighbour {
                lineage: b_lid,
                mood: mood(b_lid, a_lid),
                pop: b_pop,
            };
            let Some((attacker, why)) = aggressor(minds, &a_side, &b_side) else {
                continue;
            };
            let mut overlap = 0usize;
            for (x, y) in a_terr.iter() {
                for (dx, dy) in [(-1i32, 0), (1, 0), (0, -1), (0, 1), (0, 0)] {
                    if b_terr.contains(&(x + dx, y + dy)) {
                        overlap += 1;
                        break;
                    }
                }
                if overlap >= BORDER_WAR_BORDER_OVERLAP_MIN {
                    break;
                }
            }
            if overlap < BORDER_WAR_BORDER_OVERLAP_MIN {
                continue;
            }
            let (a_lid, b_lid) = if attacker == a_lid {
                (a_lid, b_lid)
            } else {
                (b_lid, a_lid)
            };
            if rng.random::<f32>() > 0.55 {
                continue;
            }
            // The border war's very name is where it happens: the overlap
            // scan above found the two claims touching, so the battle sits
            // on that frontier — nearest the attacker's people — instead
            // of the population midpoint, which could be far from both
            // borders and let the conquest bite land nobody was fighting
            // over.
            let a_centroid = lineage_centroid(organisms, a_lid);
            let b_centroid = lineage_centroid(organisms, b_lid);
            let (attacker_terr, defender_terr, attacker_centroid) = if attacker == a_lid.as_str() {
                (a_terr, b_terr, a_centroid)
            } else {
                (b_terr, a_terr, b_centroid)
            };
            let loc = frontier_tile(attacker_terr, defender_terr, attacker_centroid).unwrap_or_else(|| {
                battle_ground(
                    territory,
                    attacker,
                    attacker_centroid,
                    if attacker == a_lid.as_str() { b_lid } else { a_lid },
                    if attacker == a_lid.as_str() {
                        b_centroid
                    } else {
                        a_centroid
                    },
                )
            });
            let n_per_side = (8 + (rng.random::<u32>() % 6) as usize)
                .min(a_pop / 2)
                .min(b_pop / 2);
            let attacker_orgs = pick_combatants(organisms, &pop_per_lineage, a_lid, n_per_side, loc, rng);
            let defender_orgs = pick_combatants(organisms, &pop_per_lineage, b_lid, n_per_side, loc, rng);
            if attacker_orgs.is_empty() || defender_orgs.is_empty() {
                continue;
            }
            let total = attacker_orgs.len() + defender_orgs.len();
            let scale = scale_for_participants(total);
            let id = format!("border_war_{}_{}_{}", tick, a_lid, b_lid);
            let initial_a = attacker_orgs.len() as u32;
            let initial_d = defender_orgs.len() as u32;
            out.push(Battle {
                id: id.clone(),
                attackers: vec![a_lid.clone()],
                defenders: vec![b_lid.clone()],
                attacker_orgs,
                defender_orgs,
                scale,
                location: loc,
                started_tick: tick,
                ended_tick: None,
                casualties_a: 0,
                casualties_d: 0,
                outcome: None,
                initial_a,
                initial_d,
            });
            already_engaged.insert(a_lid.clone());
            already_engaged.insert(b_lid.clone());
            reasons.push((id.clone(), why));
            push_event(
                events,
                tick,
                "war_declared",
                a_lid,
                &format!(
                    "{} declared {} on {} over the border at ({},{})",
                    a_lid,
                    scale.name(),
                    b_lid,
                    loc.0,
                    loc.1
                ),
            );
            push_event(
                events,
                tick,
                "battle_began",
                &id,
                &format!(
                    "{} attacks {} ({}, {} v {})",
                    a_lid,
                    b_lid,
                    scale.name(),
                    initial_a,
                    initial_d
                ),
            );
            break;
        }
    }
    out
}

/// A tile of `a`'s claim 4-adjacent to `b`'s claim, nearest to `from`.
/// Selection is by full `(distance, x, y)` key, so the random per-process
/// iteration order of the sets cannot change which tile is chosen: the
/// same world always fights at the same frontier tile.
fn frontier_tile(
    a_terr: &HashSet<(i32, i32)>,
    b_terr: &HashSet<(i32, i32)>,
    from: (i32, i32),
) -> Option<(i32, i32)> {
    let mut best_key: (i64, i32, i32) = (i64::MAX, i32::MAX, i32::MAX);
    let mut best: Option<(i32, i32)> = None;
    for &(x, y) in a_terr.iter() {
        let adjacent = [(-1i32, 0), (1, 0), (0, -1), (0, 1)]
            .iter()
            .any(|&(dx, dy)| b_terr.contains(&(x + dx, y + dy)));
        if !adjacent {
            continue;
        }
        let dx = x as i64 - from.0 as i64;
        let dy = y as i64 - from.1 as i64;
        let key = (dx * dx + dy * dy, x, y);
        if key < best_key {
            best_key = key;
            best = Some((x, y));
        }
    }
    best
}

/// Where a battle between the two lineages takes place: on their shared
/// frontier — the tile of the attacker's claim nearest the attacker's
/// people that touches the defender's claim — or, when the two claims
/// never meet, the old half-way ground between the two populations.
/// Fighting at the border is what makes the war, the conquest that follows
/// it (land within 14 tiles of the battle) and the border on the map all
/// agree with each other.
fn battle_ground(
    territory: &HashMap<crate::intern::Sym, HashSet<(i32, i32)>>,
    a_lid: &str,
    a_centroid: (i32, i32),
    b_lid: &str,
    b_centroid: (i32, i32),
) -> (i32, i32) {
    let midpoint = (
        (a_centroid.0 + b_centroid.0) / 2,
        (a_centroid.1 + b_centroid.1) / 2,
    );
    let a_terr = territory.get(a_lid).filter(|t| !t.is_empty());
    let b_terr = territory.get(b_lid).filter(|t| !t.is_empty());
    match (a_terr, b_terr) {
        (Some(a), Some(b)) => frontier_tile(a, b, a_centroid).unwrap_or(midpoint),
        _ => midpoint,
    }
}

pub(super) fn lineage_centroid(organisms: &[crate::organism::organism::Organism], lid: &str) -> (i32, i32) {
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    let mut n = 0.0f32;
    for o in organisms {
        if !o.alive || o.lineage_id != lid {
            continue;
        }
        sx += o.x;
        sy += o.y;
        n += 1.0;
    }
    if n < 0.5 {
        (0, 0)
    } else {
        ((sx / n) as i32, (sy / n) as i32)
    }
}

pub(super) fn pick_combatants(
    organisms: &[crate::organism::organism::Organism],
    pop_per_lineage: &HashMap<String, Vec<usize>>,
    lid: &str,
    n: usize,
    near: (i32, i32),
    rng: &mut rand_chacha::ChaCha8Rng,
) -> Vec<String> {
    use rand::seq::SliceRandom;
    let mut ids: Vec<(String, f32)> = match pop_per_lineage.get(lid) {
        Some(v) => v
            .iter()
            .filter(|&&i| organisms[i].alive && organisms[i].age_stage().can_combat())
            .map(|&i| {
                let dx = organisms[i].x - near.0 as f32;
                let dy = organisms[i].y - near.1 as f32;
                (organisms[i].id.to_string(), (dx * dx + dy * dy).sqrt())
            })
            .collect(),
        None => return Vec::new(),
    };
    ids.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let take = n.min(ids.len());
    let mut chosen: Vec<String> = ids.into_iter().take(take * 2).map(|(s, _)| s).collect();
    chosen.shuffle(rng);
    chosen.truncate(take);
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(tiles: &[(i32, i32)]) -> HashSet<(i32, i32)> {
        tiles.iter().copied().collect()
    }

    #[test]
    fn a_warlike_mind_lowers_its_peoples_raid_bar() {
        // The causal lever, stated plainly: mood +1 raids on warmer grudges,
        // mood -1 needs colder ones, and the gap is exactly the lever's
        // width.
        assert!(raid_bar(1.0) > RAID_ATTITUDE_THRESHOLD);
        assert!(raid_bar(-1.0) < RAID_ATTITUDE_THRESHOLD);
        assert!((raid_bar(1.0) - raid_bar(-1.0) - 0.2).abs() < 1e-6);
        assert!((raid_bar(0.0) - RAID_ATTITUDE_THRESHOLD).abs() < 1e-6);
    }

    #[test]
    fn the_frontier_tile_is_deterministic_and_on_the_attacker_side() {
        let a = set(&[(0, 0), (1, 0), (2, 0), (3, 0)]);
        let b = set(&[(4, 0), (5, 0), (6, 0)]);
        // Only (3,0) touches b; nearest to any attacker position.
        assert_eq!(frontier_tile(&a, &b, (0, 0)), Some((3, 0)));
        // The choice cannot depend on set iteration order: the full key
        // decides, and no other tile qualifies anyway.
        assert_eq!(frontier_tile(&b, &a, (6, 0)), Some((4, 0)));
        // Disjoint claims have no frontier at all.
        let far = set(&[(50, 50)]);
        assert_eq!(frontier_tile(&a, &far, (0, 0)), None);
    }

    #[test]
    fn a_battle_sits_on_the_shared_border_or_halfway_when_there_is_none() {
        use crate::intern::Sym;
        let mut territory: HashMap<Sym, HashSet<(i32, i32)>> = HashMap::default();
        territory.insert("oak".into(), set(&[(0, 0), (1, 0), (2, 0), (3, 0)]));
        territory.insert("elm".into(), set(&[(4, 0), (5, 0), (6, 0)]));
        // Adjacent: the frontier tile of the attacker's claim.
        let loc = battle_ground(&territory, "oak", (0, 0), "elm", (6, 0));
        assert_eq!(loc, (3, 0));
        let oak: Sym = "oak".into();
        assert!(
            territory.get(&oak).unwrap().contains(&loc),
            "the battle stands on the attacker's claimed border tile"
        );
        // No shared border: the old half-way ground between the peoples.
        let mut lone: HashMap<Sym, HashSet<(i32, i32)>> = HashMap::default();
        lone.insert("oak".into(), set(&[(0, 0)]));
        lone.insert("pine".into(), set(&[(100, 100)]));
        assert_eq!(battle_ground(&lone, "oak", (0, 0), "pine", (100, 100)), (50, 50));
        // No claims at all: still the midpoint.
        assert_eq!(
            battle_ground(&HashMap::default(), "oak", (0, 0), "pine", (100, 100)),
            (50, 50)
        );
    }
}
