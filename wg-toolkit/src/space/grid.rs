//! A grid of square cells over a space's ground plane, see [`SpaceGrid`]: how the static
//! models' triangles, the water's and the plants are found near a point, a box or a
//! line, without testing them all.
//!
//! ```text
//!        x →
//!   z  ┌──────┬──────┬──────┐    each cell, by its corner of least coordinates in
//!   ↓  │      │  ┌───┼──┐   │    cells, lists the items whose bounds reach over it:
//!      │      │  │ 7 │  │   │    item 7 is in (1, 0), (2, 0), (1, 1) and (2, 1)
//!      ├──────┼──┼───┼──┼───┤
//!      │      │  └───┼──┘   │
//!      └──────┴──────┴──────┘
//! ```

use std::collections::HashMap;

use glam::{IVec2, Vec2};


/// See the module's documentation.
#[derive(Debug)]
pub struct SpaceGrid {
    /// How wide its cells are, in metres.
    side: f32,
    /// For each cell, by its corner of least coordinates in cells, the indexes of the
    /// items reaching over it.
    cells: HashMap<IVec2, Vec<u32>>,
}

impl SpaceGrid {

    /// An empty grid of cells this wide, in metres.
    pub fn new(side: f32) -> Self {
        Self { side, cells: HashMap::new() }
    }

    /// List an item, by its index, in each cell its bounds on the ground plane reach
    /// over, least then greatest coordinates.
    pub fn insert(&mut self, index: u32, min: Vec2, max: Vec2) {
        for cell in self.cells_in(min, max) {
            self.cells.entry(cell).or_default().push(index);
        }
    }

    /// The cells a box of the ground plane covers, least then greatest coordinates.
    pub fn cells_in(&self, min: Vec2, max: Vec2) -> impl Iterator<Item = IVec2> + use<> {
        let first = self.cell_of(min);
        let last = self.cell_of(max);
        (first.x..=last.x).flat_map(move |x| (first.y..=last.y).map(move |y| IVec2::new(x, y)))
    }

    /// The cell a point of the ground plane is in.
    pub fn cell_of(&self, point: Vec2) -> IVec2 {
        (point / self.side).floor().as_ivec2()
    }

    /// The items listed in a cell, by their indexes.
    pub fn items(&self, cell: IVec2) -> &[u32] {
        self.cells.get(&cell).map_or(&[], Vec::as_slice)
    }

    /// The cells listing any item, in no order.
    pub fn cells(&self) -> impl Iterator<Item = IVec2> + '_ {
        self.cells.keys().copied()
    }

    /// The cells under the line from `from` to `to` on the ground plane, in order: each
    /// it enters, one axis at a time, as far along as it crosses their sides.
    pub fn cells_along(&self, from: Vec2, to: Vec2) -> Vec<IVec2> {

        let mut cell = self.cell_of(from);
        let end = self.cell_of(to);
        let offset = to - from;

        let step = IVec2::new(
            if offset.x < 0.0 { -1 } else { 1 },
            if offset.y < 0.0 { -1 } else { 1 },
        );
        let mut next = Vec2::new(
            self.side_crossed(from.x, offset.x, cell.x),
            self.side_crossed(from.y, offset.y, cell.y),
        );
        let across = Vec2::splat(self.side) / offset.abs();

        let count = (end - cell).abs().element_sum();
        let mut cells = Vec::with_capacity(count as usize + 1);
        cells.push(cell);
        for _ in 0..count {
            if next.x < next.y {
                cell.x += step.x;
                next.x += across.x;
            } else {
                cell.y += step.y;
                next.y += across.y;
            }
            cells.push(cell);
        }
        cells

    }

    /// How far along a line, of its offset, it crosses the next side of its cell, along
    /// one axis: from `start`, by `offset`, in the cell `cell`. Never along no offset.
    fn side_crossed(&self, start: f32, offset: f32, cell: i32) -> f32 {
        if offset > 0.0 {
            ((cell + 1) as f32 * self.side - start) / offset
        } else if offset < 0.0 {
            (cell as f32 * self.side - start) / offset
        } else {
            f32::INFINITY
        }
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn walks_the_cells_under_a_line() {
        let grid = SpaceGrid::new(25.0);
        let cells = grid.cells_along(Vec2::new(1.0, 1.0), Vec2::new(60.0, 30.0));
        assert_eq!(cells, [IVec2::new(0, 0), IVec2::new(1, 0), IVec2::new(1, 1), IVec2::new(2, 1)]);
        let cells = grid.cells_along(Vec2::new(-1.0, 10.0), Vec2::new(-1.0, -40.0));
        assert_eq!(cells, [IVec2::new(-1, 0), IVec2::new(-1, -1), IVec2::new(-1, -2)]);
    }

    #[test]
    fn lists_an_item_in_each_cell_it_reaches() {
        let mut grid = SpaceGrid::new(10.0);
        grid.insert(7, Vec2::new(15.0, 5.0), Vec2::new(25.0, 12.0));
        let mut cells = grid.cells().collect::<Vec<_>>();
        cells.sort_by_key(|cell| (cell.x, cell.y));
        assert_eq!(cells, [IVec2::new(1, 0), IVec2::new(1, 1), IVec2::new(2, 0), IVec2::new(2, 1)]);
        assert_eq!(grid.items(IVec2::new(2, 1)), [7]);
        assert!(grid.items(IVec2::new(0, 0)).is_empty());
    }

}
