# Emergent stratification

The game's promise is that nothing is scripted: no era arrives on a date, no
war is scheduled, no character is handed a role. This layer keeps that
promise while making the world's social structure *real*: classes are not
labels the engine assigns, they are durable asymmetries that grow out of who
eats because of whom.

Everything lives in `crates/sim-core/src/sim/civ/society/stratification.rs`
plus small hooks in the systems it observes. There is no class list, no
hierarchy enum, no narrative state machine anywhere. The only social fact
the engine stores is a number per lineage pair.

## The one stored fact

`Simulation.patronage: FxHashMap<(Sym, Sym), PatronBond>` maps
**(dependent lineage, patron lineage) → { strength, active }**. It is
persisted with the world (absent — and empty — in saves made before this
layer existed).

Strength is accumulated by real feeding events, decayed on a beat:

* a street kitchen / bakery / tavern meal taken by a customer of another
  lineage (`sim/actions/profession/street_kitchen.rs` — `serve()`),
* a cross-lineage caravan delivering `food` or `water`
  (`sim/civ/society/trade_routes/delivery.rs` — `deliver_caravan()`).

Every `PATRON_STEP` (240) ticks `tick_patronage` decays strength ×0.75,
drops dead bonds, and re-evaluates each pair: a bond is **active** when its
strength reaches `PATRON_ACTIVE` (8) *and* the patron holds strictly more
than `PATRON_SHARE` (0.5) of the dependent's total outside supply. Two
patrons feeding equally bind no one. Bindings and unbindings are announced
as `patronage` events; that is all the narrative the layer allows itself.

## What the fact does — the five levers

Each lever is a small change to a system that already exists. None of them
mentions class, rank or title.

### 1. Class as behaviour (`organism/organism/perception.rs`, `organism/choose_action.rs`)

The perception key — the Q-table's state string — gains a 22nd character,
the lineage's position in the web: `.` free, `d` dependent, `p` patron,
`b` both. The Q-learner does the rest: a dependent's life *is* a different
state, so a different strategy is learned for it, inherited, and refined.

On top of that, ε-greedy exploration is steered (choose_action.rs, in the
exploration branch): a dependent's trials are filtered to the
trade-and-comply band (`serves_the_bound` — trade, help, rest, survival and
movement; the pool falls back untouched when the filter empties it), and a
patron's trials double their odds on the trades, works and provisioning that
widen a hold (`widens_the_hold`). Coercion is never forced — the dependent
may still pick anything; it just stops *practising* defiance.

### 2. Institutions as inherited caution (`sim/agents/growth.rs`)

A child inherits its mother's Q table with 20%-per-entry noise and ±0.03
jitter — unless its lineage stands bound: then 8% and ±0.02. Trial and
error is dearer under a patron's eye, so a dependent lineage's behaviour
sets, generation over generation: institutional inertia without a single
line of "class consciousness" code. (The mother's position reaches the birth
through `ReproductionPopulation.mother_role`.)

### 3. Plague as an amplifier (`sim/civ/civ_tick/disease.rs`, `organism_tick/vitals.rs`)

`exposure(o, crowd)` — malnutrition, crowding, lung-fouling trade — scales
both named-disease contagion and the ambient infection a body picks up from
its surroundings; `malnutrition(o)` scales how hard disease harm bites. One
outbreak therefore cuts along the economy's own lines: the fed patron's
house and the dependent's hut. No code path asks anyone's standing; the
bodies simply differ, because the economy made them differ.

### 4. Language as a register (`organism/vocabulary.rs`)

Borrowing between lineages is scaled by `pair_borrow_factor` (0.35 for an
active bond): patron and dependent keep their tongues apart. And children
inherit their family's register — `Register::Defer` for a dependent line,
`Command` for a patron: the concepts of the social register (elder,
stranger, leader, tribe, ally, trade, work) mutate thrice as often, and
*in opposite phonetic directions* — deferent words drift to the soft
consonants and vowels (`lmnrw`, `eio`), commanding ones to the hard
(`kgtdp`, `au`). Over generations, master and dependent come to sound
measurably different about the same things, and nothing ever parsed a
meaning.

### 5. The path lock (`stratification.rs::tick_path_lock`)

Every `PATH_STEP` (600) ticks each tribe's Q tables are sampled per action
family (`action_family` — the decision directives' own range tables, first
match wins). When more than `PATH_DOMINANT_SHARE` (0.55) of a tribe's
positive learning sits in one family, and the tribe has at least
`PATH_MIN_POPULATION` (24) people, its members' off-path skill values erode
×0.94 per period. Movement and subsistence never erode: a locked path must
not take the walking or the eating out of a tribe. A farming line does not
lose the *right* to forage — it loses, tick by tick, the *knowledge* of how.
Switching back is legal and hard, exactly as in the world outside.

## Reading a world

The event log tells the rest: `patronage` events on binding and unbinding,
and every later war, famine and uprising now has, behind it, a few
generations of this ledger. The map has not changed, no panel declares
anyone's class — look at two lineages' word lists, or their death rolls in
the next outbreak, to see who stood where.

## Where the hooks are

| What | Where |
|---|---|
| bond map, roles, decay/evaluation, path lock | `sim/civ/society/stratification.rs` |
| feed event: kitchen meals | `sim/actions/profession/street_kitchen.rs` (`serve()`) |
| feed event: staple caravans | `sim/civ/society/trade_routes/delivery.rs` |
| both ticks scheduled | `sim/civ/society/economy_tick.rs` (`tick_economy`) |
| perception key character | `organism/organism/perception.rs`, `basics.rs` (generalization key), call sites in `sim/simulation/organism_tick/{mod,threats}.rs` |
| exploration steering | `organism/choose_action.rs` (`serves_the_bound`, `widens_the_hold`) |
| inheritance damping & register | `sim/agents/growth.rs`, `sim/simulation/town_lod.rs` |
| borrow-rate hooks | `sim/agents/social/{knowledge,signals}.rs` |
| exposure & harm | `sim/civ/civ_tick/disease.rs`, `sim/simulation/organism_tick/vitals.rs` |

Tests live next to the code: `stratification.rs` covers binding share,
decay, announcements, families and erosion; `vocabulary.rs` covers register
divergence.
