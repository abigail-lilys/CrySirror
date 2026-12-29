// SPDX-License-Identifier: MPL-2.0
//! Single-vector progressive P pictures. Vector coordinates use quarter-luma
//! units, matching crysirror-codec-wmv's vc1_predict_p_mv. Search only even
//! pixel displacements so both luma and 4:2:0 chroma copy whole samples.
use super::Bits;
pub(super) type Vector = [i32; 2];

pub(super) fn search(previous: &[u8], rgba: &[u8], w: usize, h: usize) -> Vec<Option<Vector>> {
    let mut out = Vec::with_capacity(w.div_ceil(16) * h.div_ceil(16));
    for y in (0..h).step_by(16) {
        for x in (0..w).step_by(16) {
            let bw = (w - x).min(16);
            let bh = (h - y).min(16);
            let matches = |[dx, dy]: Vector| {
                let sx = (x as i32 + dx) as usize;
                let sy = (y as i32 + dy) as usize;
                if sx > w - bw || sy > h - bh {
                    return false;
                }
                let same = |row: usize| {
                    let a = ((y + row) * w + x) * 4;
                    let b = ((sy + row) * w + sx) * 4;
                    rgba[a..a + bw * 4] == previous[b..b + bw * 4]
                };
                // Reject displaced blocks with matching background on the
                // first row before comparing the intervening scanlines.
                same(0) && same(bh - 1) && (1..bh - 1).all(same)
            };
            let mut mv = None;
            if matches([0, 0]) {
                mv = Some([0, 0]);
            } else {
                'search: for d in [2, 4, 8, 16] {
                    for [dx, dy] in [
                        [d, 0],
                        [-d, 0],
                        [0, d],
                        [0, -d],
                        [d, d],
                        [-d, d],
                        [d, -d],
                        [-d, -d],
                    ] {
                        if matches([dx, dy]) {
                            mv = Some([dx * 4, dy * 4]);
                            break 'search;
                        }
                    }
                }
            }
            out.push(mv);
        }
    }
    out
}

// SMPTE 421M 8.3.5.3.4–5. Intra neighbors contribute zero vectors. At the
// right edge the diagonal candidate comes from the preceding column.
fn predict(mvs: &[Option<Vector>], mw: usize, x: usize, y: usize) -> (Vector, bool) {
    let i = y * mw + x;
    let left = if x > 0 {
        mvs[i - 1].unwrap_or_default()
    } else {
        [0, 0]
    };
    if y == 0 {
        return (left, false);
    }
    let above = mvs[i - mw].unwrap_or_default();
    if mw == 1 {
        return (above, false);
    }
    let diag = if x + 1 == mw { i - mw - 1 } else { i - mw + 1 };
    let b = mvs[diag].unwrap_or_default();
    let mut pred = [0; 2];
    for axis in 0..2 {
        let (a, c) = (above[axis], left[axis]);
        pred[axis] = b[axis].clamp(a.min(c), a.max(c));
    }
    // Bounds on the predictor are relative to the current macroblock.
    pred[0] = pred[0].clamp(-60 - x as i32 * 64, (mw - x) as i32 * 64 - 4);
    pred[1] = pred[1].clamp(-60 - y as i32 * 64, (mvs.len() / mw - y) as i32 * 64 - 4);
    let distant = |v: Vector| (v[0] - pred[0]).abs() + (v[1] - pred[1]).abs() > 32;
    if x > 0 && (distant(above) || distant(left)) {
        (above, true)
    } else {
        (pred, false)
    }
}

// No residual coefficients: SKIPMB when prediction matches, otherwise
// MVTAB=0 escape with a wrapped vector delta. The hybrid bit follows the
// differential (and is present even for a skipped block).
pub(super) fn write(
    bits: &mut Bits,
    mvs: &[Option<Vector>],
    mw: usize,
    x: usize,
    y: usize,
    q: i32,
) -> bool {
    let Some(mv) = mvs[y * mw + x] else {
        bits.put(0, 1);
        return false;
    };
    let (pred, hybrid) = predict(mvs, mw, x, y);
    bits.put(u32::from(mv == pred), 1);
    if mv != pred {
        bits.code(wmv_decoder::vc1_tables::inter_mv_escape_code());
        // Unary MVMODE=1 selects half-pel bilinear above PQUANT 12.
        let shift = u8::from(q > 12);
        bits.put(((mv[0] - pred[0]) >> shift) as u32, 9 - shift);
        bits.put(((mv[1] - pred[1]) >> shift) as u32, 8 - shift);
    }
    if hybrid {
        bits.put(1, 1);
    }
    true
}
