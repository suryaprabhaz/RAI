//! Local visual change detection, inspired by computer-use agents that watch
//! the screen themselves instead of spending model turns asking "did anything
//! change?". A capture is reduced to a tiny grayscale grid, split into tiles,
//! and compared tile-by-tile. Everything here is pure Rust and unit-tested;
//! no model calls are involved.

/// Width of the comparison grid (BUADive-style tiny sample of the screen).
pub const GRID_W: u32 = 96;
/// Height of the comparison grid.
pub const GRID_H: u32 = 54;
/// The grid is split into this many tiles (8 x 6 tiles of 12x9 pixels).
pub const TILES: u32 = 48;
/// Per-tile mean brightness difference (0-255) counted as "this tile changed".
pub const TILE_CHANGE_THRESHOLD: u8 = 6;

/// A downsampled grayscale snapshot of the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeGrid {
    pub width: u32,
    pub height: u32,
    /// Row-major luminance bytes, `width * height` long.
    pub gray: Vec<u8>,
}

/// Box-filters an RGBA buffer into a luminance grid. Works for any input
/// size; pixels are averaged, never skipped, so the grid is stable across
/// scale factors.
pub fn grid_from_rgba(rgba: &[u8], width: u32, height: u32) -> ChangeGrid {
    let mut gray = vec![0u8; (GRID_W * GRID_H) as usize];
    if width == 0 || height == 0 || rgba.len() < (width * height * 4) as usize {
        return ChangeGrid { width: GRID_W, height: GRID_H, gray };
    }
    // Accumulate into float cells, then average.
    let mut sums = vec![0f64; gray.len()];
    let mut counts = vec![0u32; gray.len()];
    for y in 0..height {
        let gy = ((y as u64 * GRID_H as u64) / height as u64) as u32;
        for x in 0..width {
            let gx = ((x as u64 * GRID_W as u64) / width as u64) as u32;
            let index = ((y * width + x) * 4) as usize;
            // Rec. 601 luma, the same weighting screenshot pipelines use.
            let luminance =
                0.299 * rgba[index] as f64 + 0.587 * rgba[index + 1] as f64 + 0.114 * rgba[index + 2] as f64;
            let cell = (gy * GRID_W + gx) as usize;
            sums[cell] += luminance;
            counts[cell] += 1;
        }
    }
    for (index, sum) in sums.iter().enumerate() {
        let count = counts[index].max(1);
        gray[index] = (sum / count as f64).round().clamp(0.0, 255.0) as u8;
    }
    ChangeGrid { width: GRID_W, height: GRID_H, gray }
}

fn tile_bounds(index: u32) -> (u32, u32, u32, u32) {
    let tiles_x = 8;
    let tiles_y = TILES / tiles_x;
    let tile_w = GRID_W / tiles_x;
    let tile_h = GRID_H / tiles_y;
    let tx = index % tiles_x;
    let ty = index / tiles_x;
    (tx * tile_w, ty * tile_h, tile_w, tile_h)
}

/// Mean luminance of one tile.
fn tile_mean(grid: &ChangeGrid, index: u32) -> u8 {
    let (x0, y0, w, h) = tile_bounds(index);
    let mut total = 0u64;
    let mut count = 0u64;
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            total += grid.gray[(y * grid.width + x) as usize] as u64;
            count += 1;
        }
    }
    if count == 0 {
        return 0;
    }
    (total / count) as u8
}

/// Counts how many tiles differ between two grids. Grids of different sizes
/// (should not happen in practice) compare as fully changed.
pub fn changed_tiles(a: &ChangeGrid, b: &ChangeGrid) -> u32 {
    if a.width != b.width || a.height != b.height || a.gray.len() != b.gray.len() {
        return TILES;
    }
    let mut changed = 0;
    for index in 0..TILES {
        let delta = tile_mean(a, index).abs_diff(tile_mean(b, index));
        if delta > TILE_CHANGE_THRESHOLD {
            changed += 1;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(value: u8) -> Vec<u8> {
        let mut rgba = Vec::with_capacity((GRID_W * GRID_H * 4) as usize);
        for _ in 0..(GRID_W * GRID_H) {
            rgba.extend_from_slice(&[value, value, value, 255]);
        }
        rgba
    }

    #[test]
    fn solid_screens_produce_matching_grids() {
        let a = grid_from_rgba(&solid(10), GRID_W, GRID_H);
        let b = grid_from_rgba(&solid(10), GRID_W, GRID_H);
        assert_eq!(changed_tiles(&a, &b), 0);
        assert!(a.gray.iter().all(|&v| v == 10));
    }

    #[test]
    fn a_bright_patch_changes_only_its_tile() {
        let mut base = solid(10);
        // Draw a bright block inside the first tile's area.
        let tile_w = GRID_W / 8;
        let tile_h = GRID_H / 6;
        for y in 0..tile_h {
            for x in 0..tile_w {
                let index = ((y * GRID_W + x) * 4) as usize;
                base[index] = 200;
                base[index + 1] = 200;
                base[index + 2] = 200;
            }
        }
        let a = grid_from_rgba(&solid(10), GRID_W, GRID_H);
        let b = grid_from_rgba(&base, GRID_W, GRID_H);
        assert_eq!(changed_tiles(&a, &b), 1);
    }

    #[test]
    fn tiny_differences_stay_below_the_threshold() {
        let a = grid_from_rgba(&solid(10), GRID_W, GRID_H);
        let b = grid_from_rgba(&solid(12), GRID_W, GRID_H);
        assert_eq!(changed_tiles(&a, &b), 0);
    }

    #[test]
    fn mismatched_sizes_count_as_fully_changed() {
        let a = ChangeGrid { width: 8, height: 8, gray: vec![0; 64] };
        let b = ChangeGrid { width: 9, height: 9, gray: vec![0; 81] };
        assert_eq!(changed_tiles(&a, &b), TILES);
    }

    #[test]
    fn downsample_handles_non_grid_aligned_input() {
        // 100x70 input: uneven cells must still cover every pixel.
        let rgba = vec![60u8; (100 * 70 * 4) as usize]
            .chunks_exact(4)
            .flat_map(|_| [60, 60, 60, 255])
            .collect::<Vec<_>>();
        let grid = grid_from_rgba(&rgba, 100, 70);
        assert_eq!(grid.width, GRID_W);
        assert_eq!(grid.height, GRID_H);
        assert!(grid.gray.iter().all(|&v| (50..=70).contains(&v)));
    }
}
