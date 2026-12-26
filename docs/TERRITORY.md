# Territory — how the borders a player sees are made

The territory layer is the map's answer to "whose land is this". The
mechanism below keeps the game's promise — nothing is scripted, the borders
are only where people actually live and what they actually built — while
making what it draws look the way a mainstream civilisation map reads:
one owner per tile, borders that grow out of settlements, borders that
**wrap the houses and fields**, wars fought **at the border**, and no
dead tribes haunting the map.

## The model

Land is claimed around **anchors** — the things that actually occupy the
ground — and a claim is **exclusive**:

* **Passive claims** — a person's home stamps the ground (radius 1, or 4
  with the territory/borders discovery) every 40 ticks; every settlement
  asserts its own reach (radius `3 + tier`: camp 4 … city 8); and on the
  600-tick territory beat every **operational building** claims a radius-2
  disc and every **farm plot** a radius-2 disc — the physical footprint.
  Passive claims only take land **nobody holds**: neighbouring villages
  each re-stamping every cycle used to flip the shared tiles' owner twice
  per cycle — the flicker — and grow a permanent "contested" overlap the
  map pulsed white over. That is gone.
* **Assertive claims** — a deliberate act (`claim_land`, an
  `establish_borders` demarcation, a war cession, a conquest) takes held
  land and **transfers** it: the previous holder's set loses the tile the
  moment the winner's gains it. A seizure is a fact, not a shadow.

The per-lineage cap is the settlement ladder, not a flat number
(`400 + 200 × tier`: wilderness 400 … city 1400): a polity's border grows
with what it actually is. When the cap binds, eviction measures from the
**lineage's own centre** (its living members' centroid), so a capped
tribe's shape holds still instead of rotating.

## War happens at the border (`warfare/spawning.rs`)

A battle's ground used to be the midpoint of the two populations — often
wilderness far from either border, while the conquest that followed took
land within 14 tiles of it that nobody was fighting over. Now the fight
stands on the **shared frontier**: the tile of the attacker's claim that
touches the defender's claim, nearest the attacker's people, chosen by a
full `(distance, x, y)` key so it is deterministic. The border war path
(the one that already required the two claims to touch) uses the same
frontier; tribes with no shared border still meet halfway. The war, the
conquest bite, and the border the player sees now agree on where the line
is.

## Wars people actually walk to (`warfare/battles.rs`, `warfare/march.rs`)

A war used to be a ledger: the roster fought wherever each member
happened to stand (within an invisible 25-tile ring, far beyond the dust
the map draws), a token band of six set out at the battle's start and
was never recalled, and the battle timed out after 200 ticks — a third
of a day — before a marcher could arrive. The probe measured it: of a
battle's roster, on average **58 tiles from the field, 1 of 26 at the
front**.

Now war is people at a front:

* **The melee ring is the drawn ring** — `AT_BATTLE` is 6 tiles, matching
  the client's battle dust (`battleRadius` 2.5–5). Only fighters standing
  in the churn trade blows; a battle between far capitals is a march that
  has not yet arrived, not a ledger being subtracted from afar.
* **The band is the roster** — every picked fighter marches (`MARCHERS`
  16 per side per dispatch), along the roads.
* **The march survives the day** — a battle lasts 720 ticks (a day of
  marching and fighting), and every 10 ticks the live battles re-dispatch
  their fighters: anyone whose march was outranked (hunger, night, a
  dance, fear — a march is an intent like any other) sets out again, and
  a fighter busy on an errand is **recalled**. Migration and the
  open-land expedition leave a war marcher alone, and a war march
  outranks every non-survival intent. Night still camps the warband on
  the road — soldiers sleep.
* **The wounded break** — a fighter wounded below a quarter health may
  leave for home, fearful ones often, bold ones seldom (unchanged).

The probe, same seed, day 45: fighters within the melee ring **0 → 4 of
16** (9 of 16 within the old 25-tile ring), every casualty happening
between people standing at the field. Local raids and border wars
converge and hold the front; a war between capitals 168 tiles apart is
a weeks-long march, as it should be.

## The territory beat (`normalize_territory`, every 600 ticks)

Four normalisations, each driven only by the living:

1. a settlement with residents asserts its reach, and the footprint —
   operational buildings and farm plots — claims its discs (above);
2. every claimed tile is re-validated against the anchors that hold it —
   within 4 tiles of a member's home, within 2 of an owned building or
   farm, or inside the settlement's reach. Tiles nothing anchors any
   more decay: a tribe that moved away, or died, leaves its land. A
   lineage with **no living members** loses its whole claim — the land of
   the dead stops shadowing the map;
3. a tile two lineages still both claim (a save from before claims became
   exclusive) is adjudicated to the lineage whose nearest anchor is
   closer;
4. the inverse map (`tile_owner`, which drives rival pressure and the
   hover card) is kept in lockstep with the sets through all of the above.

## What the player sees

The wire frame sends each lineage's tile set (and the — now genuinely rare
and transient — contested list). The client paints the light fill per
lineage and draws a border segment wherever a claimed tile has a neighbour
its owner does not also own: with exclusive claims, that is exactly the
outer boundary of a polity's land, the way civilisation games draw it.

Ghost territory is gone, borders do not flicker, and land changes hands
only through a real event: growth, migration, seizure or conquest.

## Where things live

| What | Where |
|---|---|
| claims, modes, tier cap, normalisation, footprint anchors | `sim/simulation/territory.rs` |
| the beat is scheduled | `sim/simulation/tick.rs` (`TERRITORY_STEP`) |
| home stamping (passive) | `sim/simulation/organism_tick/setup.rs` |
| assertive actions | `sim/actions/warfare/claim_land.rs`, `sim/actions/governance/establish_borders.rs` |
| battles at the frontier | `sim/civ/society/warfare/spawning.rs` (`frontier_tile`, `battle_ground`) |
| war cessions, conquests | `sim/civ/society/warfare/wars.rs`, `territory.rs` |
| frame serialisation | `sim/storage/serialize/frame.rs` |
| border drawing | `apps/web/src/game/render/cf/overlays/paint-ground.ts` |
| diagnostics | `crates/sim-core/examples/territory_probe.rs` — one CSV row per simulated day: claimed, contested, ghost, components, churn, cap hits, building/farm/population coverage, battles on the front |

Two probe runs, same seed (42), day 40, ~965 people:

| measure | before | after |
|---|---|---|
| own operational buildings inside own border | 159 / 733 (**22%**) | 815 / 844 (**97%**) |
| own farm plots inside own border | 22 / 151 (**15%**) | 141 / 141 (**100%**) |
| members standing on own land | 23% | 40% (the rest are foragers, as they should be) |
| daily tile-ownership churn | 0.100 | 0.028 |
| contested overlap tiles | 0 | 0 |
| ghost tiles of the dead | 0 | 0 |

The earlier exclusivity numbers (contested 422 → 0, ghost 123 → 0) still
hold: every tile has exactly one holder, and it changes hands only through
a real event — growth, migration, seizure or conquest.
