# The collective mind — one evolving network per civilisation

Every lineage carries a **collective mind**: a small fixed-topology network
(8 inputs → 10 hidden → 6 tendencies) that is the civilisation's
character. It is not a brain for individuals — every person remains the
Q-learner they always were. The mind is the *culture's* lens, shaped by
nothing but how the lineage actually lived and fared, and it steers the
civilisation through levers the simulation already had.

Nothing scripted, nothing centralised: a mind is grown deterministically
from the world seed on first sight, and everything after that is
consequence.

## Shaped by the members, long term

Every **day** (600 ticks, `civ::society::mindnet::tick_minds`):

1. the lineage's macro state flows in — hunger, literacy, era, at-war,
   trade, wealth, unrest, crowding, all read from the tick's own
   aggregates and ledgers;
2. the mind's expressed tendencies get **credit** from four fortunes —
   population, nutrition, **trade growth** and **war outcome** (victories
   earn, defeats cost) — and the wiring is reinforced or pruned
   accordingly (Hebbian, gated by the credit): a people that thrived
   while trading grows a mercantile mind; a people that **keeps winning
   wars** grows a conqueror's, on victory itself;
3. the day's tendencies fold into the **mood**, a slow EMA that is what
   actually steers (below) — a national character turns on what
   persists, not on a single day's noise;
4. a whisper of deterministic mutation keeps sibling minds from
   collapsing into one.

Generations of this is what "national character" is in this world: the
columns of `cargo run -p sim-core --example mind_probe -- 42 30` drift as
the world lives — trade strengthening through the expansion years, the
guidance a civilisation gives its people changing from `socialize` to
`trade` to `rest` as its fortunes turn.

## Strong macro influence — through the levers that already exist

* **Guidance.** The strongest **mood** above a hysteresis threshold
  becomes the lineage's strategy directive (`lineage_strategies`), which
  every member's own decision machinery already follows — the exact lever
  a player's strategy objectives turn. A warlike mind makes a warlike
  civilisation, member by member, without a single individual being
  scripted. The mood's momentum means one bad harvest does not flip a
  people's orders: 0.66 → 0.15 guidance flips per day.
* **War.** The war mood moves the **raid bar**
  (`warfare::spawning::raid_bar`): a warlike collective mind tolerates a
  warmer grudge before its people go raiding, a peaceful one needs a
  colder one. With the war credit above this closes the loop —
  conquerors' minds grow on victory, and warlike minds make more war.
  Measured as the aggressors' war-mood minus everyone else's: −0.04 →
  +0.09 on the 120-day run, positive on 3 of 4 seeds.
* **Unrest.** The Unity mood calms or stirs `lineage_unrest` a little
  each day — a united people holds together under strain, a divided one
  unravels.
* **News.** When the mood flips sign hard enough to matter, the event
  log says so ("the collective mind of the Mebit turned warlike") —
  the chronicle of a civilisation's character turning.

## Minds meet

* **Trade blends them.** Every completed cross-lineage caravan delivery
  blends the two minds' weights a little (`minds_meet`) — civilisations
  that keep trading converge in stance, the way their tongues already
  converge through word borrowing. Two markets, two tongues, one mind.
* **Conquest strikes.** A conquest bends the loser's mind toward the
  winner's (`mind_strike`): the dimensions the beaten people were
  leaning on are suppressed, the conqueror's stance pressed in — a
  broken people's character is rewritten by who broke them, and their
  next generation is steered by it.
* **Wars clash.** A **declared war drives the two minds apart**
  (`minds_clash` on `declare_war`): the difference between their stances
  is amplified, both directions — two peoples at war grow into
  caricatures of their own characters. Hatred is divergence; trade is
  convergence; both are history's forces on culture. Measured
  differentiation across civilisations' minds: 1.16 → 2.4–2.9 mean
  pairwise stance distance.
* **Minds fade.** A lineage with no living members is shaped no more:
  its mind's vigor decays each day and takes its influence with it;
  below a whisper the mind is dropped. A dead civilisation's mind, like
  its land, stops shadowing the world. Its last guidance expires on its
  own clock.

## Where things live

| What | Where |
|---|---|
| the network, its shaping, blending, striking, fading | `sim/civ/society/mindnet.rs` |
| the beat is scheduled | `sim/civ/society/economy_tick.rs` (`MIND_STEP`) |
| trade blending hook | `sim/civ/society/trade_routes/delivery.rs` |
| conquest strike hook | `sim/simulation/territory.rs` (`apply_conquests`) |
| guidance pickup by members | `sim/command/tribes.rs` (`refresh_lineage_guidance` — pre-existing) |
| persistence | `sim/storage/persistence/` (serde-default; old saves load with no minds and grow fresh ones) |
| diagnostics | `crates/sim-core/examples/mind_probe.rs` — per-day tendencies, guidance, mind counts, plus the calibration scoreboard: `sep` differentiation, `flips` guidance persistence, `infl` the aggressor-vs-rest war-mood gap |
| the war lever | `warfare/spawning.rs` (`raid_bar`) — the mood's direct hand on the decision to go to war |

## The training runs (seed 42, 120 days; seeds 7/100/2024, 60 days)

The long-horizon calibration loop (`mind_probe`, release build):

| measure | before | after |
|---|---|---|
| differentiation (mean pairwise stance distance) | 1.16 | 2.8 (2.6–2.9 across seeds) |
| guidance flips per day | 0.66 | 0.15 (0.10–0.23 across seeds) |
| aggressors' war-mood vs the rest | −0.04 | +0.09 (positive on 3 of 4 seeds) |

What the loop tuned: `CLASH` 0.03 → 0.02 (0.03 saturated every civilisation
into a caricature — mean |tendency| 0.76 — before the day's credit could
steer anything); the raid lever width 0.1; the mood EMA rate 0.25
(stability without rigidity).

## Tests

Six next to the code: shaping by fortune (reinforce/prune), convergence
by trade, bending by conquest, fading of the dead, guidance the decision
layer recognises, and bit-exact determinism per seed.
