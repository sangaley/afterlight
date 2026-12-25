//! The way a spacewalker goes: out of the lock, round the hulls as they
//! really are, to the block they're after, and back.
//!
//! The two hulls are laid on a grid the size of a block, and the way across
//! it is the cheapest one. Open space is the going; the ship's own plating
//! can be crossed where a lock sits inside the hull, but not for a stroll;
//! and the hulk is only entered at the very end. Then the corners are pulled
//! straight, so what's left is a few long legs, not a staircase.
//!
//! It used to be a straight line from wherever the hand happened to stand,
//! with the whole wreck taken for one big circle to slide round.

use bevy::prelude::*;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::building::GRID_SIZE;

/// What a cell costs to cross, against open space's 1.
const OWN_HULL: u32 = 5;
const HULK: u32 = 12;
/// Cells of open space kept round everything, to go round it in.
const MARGIN: i32 = 4;
/// Most cells looked at: farther apart than that, the cells are bigger.
const MOST_CELLS: f32 = 50_000.0;

struct Ground {
    lo: Vec2,
    size: IVec2,
    cell: f32,
    cost: Vec<u32>,
}

impl Ground {
    fn at(&self, p: Vec2) -> IVec2 {
        ((p - self.lo) / self.cell).floor().as_ivec2().clamp(IVec2::ZERO, self.size - IVec2::ONE)
    }

    fn middle(&self, c: IVec2) -> Vec2 {
        self.lo + (c.as_vec2() + 0.5) * self.cell
    }

    fn index(&self, c: IVec2) -> usize {
        (c.y * self.size.x + c.x) as usize
    }

    fn inside(&self, c: IVec2) -> bool {
        c.x >= 0 && c.y >= 0 && c.x < self.size.x && c.y < self.size.y
    }

    fn cost(&self, c: IVec2) -> u32 {
        self.cost[self.index(c)]
    }

    /// Nothing but open space on the straight line between two points.
    fn clear(&self, a: Vec2, b: Vec2) -> bool {
        let steps = (a.distance(b) / (self.cell * 0.3)).ceil().max(1.0) as usize;
        (0..=steps).all(|i| self.cost(self.at(a.lerp(b, i as f32 / steps as f32))) == 1)
    }
}

/// The way from `from` to `to` round the ship's own blocks (`own`) and the
/// hulk's (`hulk`), all in one frame: the points to make for in turn, the
/// last of them `to`. Blocks are given by the middles of the cells they fill.
pub fn plan_route(from: Vec2, to: Vec2, own: &[Vec2], hulk: &[Vec2]) -> Vec<Vec2> {
    let (mut lo, mut hi) = (from.min(to), from.max(to));
    for p in own.iter().chain(hulk) {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let span = hi - lo + Vec2::splat(GRID_SIZE * (MARGIN * 2) as f32);
    let cell = GRID_SIZE * (span.x * span.y / (GRID_SIZE * GRID_SIZE) / MOST_CELLS).sqrt().max(1.0);
    let lo = lo - Vec2::splat(cell * MARGIN as f32);
    let size = ((hi - lo) / cell).ceil().as_ivec2() + IVec2::splat(MARGIN);
    let mut ground = Ground { lo, size, cell, cost: vec![1; (size.x * size.y) as usize] };
    for (blocks, cost) in [(own, OWN_HULL), (hulk, HULK)] {
        for p in blocks {
            // Its corners as well as its middle: a hull lying at an angle to
            // the grid has no holes in it.
            for d in [Vec2::ZERO, Vec2::new(1.0, 1.0), Vec2::new(-1.0, 1.0), Vec2::new(1.0, -1.0), Vec2::new(-1.0, -1.0)] {
                let i = ground.index(ground.at(*p + d * GRID_SIZE * 0.3));
                ground.cost[i] = ground.cost[i].max(cost);
            }
        }
    }

    let (start, goal) = (ground.at(from), ground.at(to));
    let Some(cells) = cheapest(&ground, start, goal) else { return vec![to] };
    let mut points = vec![from];
    points.extend(cells.iter().skip(1).map(|c| ground.middle(*c)));
    if points.len() > 1 {
        points.pop();
    }
    points.push(to);
    straighten(&ground, points)
}

/// A* over the grid, corners never cut.
fn cheapest(ground: &Ground, start: IVec2, goal: IVec2) -> Option<Vec<IVec2>> {
    let guess = |c: IVec2| {
        let d = (goal - c).abs();
        (10 * d.max_element() + 4 * d.min_element()) as u32
    };
    let mut best = vec![u32::MAX; ground.cost.len()];
    let mut came: Vec<u32> = vec![u32::MAX; ground.cost.len()];
    let mut open = BinaryHeap::new();
    best[ground.index(start)] = 0;
    open.push(Reverse((guess(start), ground.index(start) as u32)));
    let cell_of = |i: usize| IVec2::new(i as i32 % ground.size.x, i as i32 / ground.size.x);
    while let Some(Reverse((f, i))) = open.pop() {
        let i = i as usize;
        let c = cell_of(i);
        if c == goal {
            let mut path = vec![c];
            let mut at = i;
            while came[at] != u32::MAX {
                at = came[at] as usize;
                path.push(cell_of(at));
            }
            path.reverse();
            return Some(path);
        }
        if f > best[i].saturating_add(guess(c)) {
            continue; // a better way here was found since
        }
        for step in [IVec2::X, IVec2::Y, IVec2::NEG_X, IVec2::NEG_Y, IVec2::ONE, IVec2::NEG_ONE, IVec2::new(1, -1), IVec2::new(-1, 1)] {
            let n = c + step;
            if !ground.inside(n) {
                continue;
            }
            let cost = ground.cost(n);
            let diagonal = step.x != 0 && step.y != 0;
            if diagonal {
                let worst = cost.max(ground.cost(c));
                if ground.cost(c + IVec2::new(step.x, 0)) > worst || ground.cost(c + IVec2::new(0, step.y)) > worst {
                    continue;
                }
            }
            let g = best[i] + cost * if diagonal { 14 } else { 10 };
            let j = ground.index(n);
            if g < best[j] {
                best[j] = g;
                came[j] = i as u32;
                open.push(Reverse((g + guess(n), j as u32)));
            }
        }
    }
    None
}

/// Drop every point that can be flown past in a straight line through open
/// space. The first, where they already are, goes as well.
fn straighten(ground: &Ground, points: Vec<Vec2>) -> Vec<Vec2> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < points.len() {
        let mut j = i + 1;
        for k in (i + 2..points.len()).rev() {
            if ground.clear(points[i], points[k]) {
                j = k;
                break;
            }
        }
        out.push(points[j]);
        i = j;
    }
    out
}

/// Go `step` along `route` from `pos`, taking the points in turn from `next`:
/// where that comes to, and which way they were heading. True once the last
/// point is reached. A long step (time running fast) rounds corners the same
/// as a short one.
pub fn go_along(pos: &mut Vec2, route: &[Vec2], next: &mut usize, mut step: f32) -> (bool, Option<Vec2>) {
    let mut heading = None;
    while let Some(&to) = route.get(*next) {
        let (way, far) = (to - *pos, pos.distance(to));
        if far > 0.01 {
            heading = Some(way / far);
        }
        if far > step {
            *pos += way / far * step;
            return (false, heading);
        }
        *pos = to;
        step -= far;
        *next += 1;
    }
    (true, heading)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(x: std::ops::RangeInclusive<i32>, y: std::ops::RangeInclusive<i32>) -> Vec<Vec2> {
        x.flat_map(|x| y.clone().map(move |y| IVec2::new(x, y).as_vec2() * GRID_SIZE)).collect()
    }

    fn length(from: Vec2, route: &[Vec2]) -> f32 {
        route.iter().fold((0.0, from), |(sum, at), p| (sum + at.distance(*p), *p)).0
    }

    /// How much of the way is inside any of `blocks`.
    fn inside(from: Vec2, route: &[Vec2], blocks: &[Vec2]) -> f32 {
        let mut at = from;
        let mut sum = 0.0;
        for p in route {
            let n = (at.distance(*p) / 5.0).ceil().max(1.0) as usize;
            for i in 0..n {
                let q = at.lerp(*p, i as f32 / n as f32);
                if blocks.iter().any(|b| (q - *b).abs().max_element() < GRID_SIZE * 0.45) {
                    sum += at.distance(*p) / n as f32;
                }
            }
            at = *p;
        }
        sum
    }

    /// Nothing in the way: straight there.
    #[test]
    fn open_space_is_a_straight_line() {
        let to = Vec2::new(2_000.0, 700.0);
        assert_eq!(plan_route(Vec2::ZERO, to, &[], &[]), vec![to]);
    }

    /// Round the hulk's real shape: into the mouth of a U, not round the
    /// circle it would fit in, and never through its walls.
    #[test]
    fn it_goes_round_the_hulk_as_it_is() {
        // A U open to the left, the block wanted at the back of it.
        let mut hulk = cells(20..=40, 10..=12);
        hulk.extend(cells(20..=40, -12..=-10));
        hulk.extend(cells(38..=40, -9..=9));
        let to = Vec2::new(38.0, 0.0) * GRID_SIZE;
        let route = plan_route(Vec2::ZERO, to, &[], &hulk);
        assert!(length(Vec2::ZERO, &route) < to.length() * 1.05, "went the long way round: {route:?}");
        // From behind it, the way in is round one of its arms.
        let from = Vec2::new(60.0, 0.0) * GRID_SIZE;
        let route = plan_route(from, Vec2::new(30.0, 0.0) * GRID_SIZE, &[], &hulk);
        assert!(inside(from, &route, &hulk) < 1.0, "through the wall: {route:?}");
        assert!(route.len() <= 6, "a staircase, not a way: {route:?}");
    }

    /// Out of a lock inside the ship by its nearest side, not along the hull.
    #[test]
    fn it_leaves_the_ship_the_short_way() {
        let ship = cells(-20..=20, -4..=4);
        let to = Vec2::new(3_000.0, 1_500.0);
        let from = Vec2::new(-5.0, 2.0) * GRID_SIZE;
        let route = plan_route(from, to, &ship, &[]);
        assert!(inside(from, &route, &ship) < GRID_SIZE * 4.0, "{:.0} through the hull: {route:?}", inside(from, &route, &ship));
    }

    /// A hulk lying at an angle is still solid.
    #[test]
    fn a_turned_hulk_has_no_holes() {
        let turn = Vec2::from_angle(0.6);
        let hulk: Vec<Vec2> = cells(20..=21, -15..=15).into_iter().map(|p| turn.rotate(p)).collect();
        let to = turn.rotate(Vec2::new(40.0, 0.0) * GRID_SIZE);
        let route = plan_route(Vec2::ZERO, to, &[], &hulk);
        assert!(inside(Vec2::ZERO, &route, &hulk) < 30.0, "through it: {route:?}");
        assert!(length(Vec2::ZERO, &route) > to.length() * 1.05);
    }

    /// One long step gets as far as many short ones, round the same corners.
    #[test]
    fn a_long_step_follows_the_route() {
        let route = [Vec2::new(100.0, 0.0), Vec2::new(100.0, 100.0)];
        let (mut pos, mut next) = (Vec2::ZERO, 0);
        let (done, heading) = go_along(&mut pos, &route, &mut next, 150.0);
        assert!(!done && pos.distance(Vec2::new(100.0, 50.0)) < 0.01, "{pos}");
        assert_eq!(heading, Some(Vec2::Y));
        assert!(go_along(&mut pos, &route, &mut next, 50.1).0);
    }
}
