use super::super::ctx::ActionCtx;
use crate::world::grid::TrailKind;

pub fn apply(ctx: &mut ActionCtx) -> f32 {
    let (ix, iy) = (ctx.ix, ctx.iy);
    ctx.sim.grid.leave_trail(ix, iy, TrailKind::Path, 1.8);
    ctx.sim.grid.add_structure(ix, iy, 0.015);
    ctx.sim.active_structure_tiles.insert((ix, iy));
    ctx.think("claiming this land");
    ctx.discover("territory", "claimed new territory");
    let lid = ctx.lid.clone();
    // A deliberate act of seizure: it takes held land too (see
    // `Claim::Assertive` in `simulation/territory.rs`).
    ctx.sim
        .claim_territory_with(&lid, ix, iy, 3, crate::sim::simulation::Claim::Assertive);
    0.008
}
