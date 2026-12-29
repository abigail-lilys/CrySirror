// SPDX-License-Identifier: MPL-2.0
//! SELBTN.MOJI_SIZE sets glyph size, letter spacing, line spacing and
//! full-width cells per line. The native save stores item-local glyphs.
use crate::native_vm::runtime::{
    CommandContext,
    globals::{BtnSelectRuntimeState, MwndGlyphState},
    tables::{AssetTables, SelBtnTemplate},
};
use std::borrow::Cow;

impl BtnSelectRuntimeState {
    /// Mirror SceneVm::cpp_btn_select_param. Loaded items carry their own
    /// filenames. Shadow and outline are glyph fields, and slot 27 does
    /// not restore transient m_sync_type.
    pub(crate) fn current_template<'a>(&self, tables: &'a AssetTables) -> Cow<'a, SelBtnTemplate> {
        let Some(p) = self.saved_cur_param.as_ref() else {
            return tables
                .sel_btn_templates
                .get(self.template_no.max(0) as usize)
                .map(Cow::Borrowed)
                .unwrap_or_default();
        };
        Cow::Owned(SelBtnTemplate {
            base_file: String::new(),
            filter_file: String::new(),
            base_pos: (p[0], p[1]),
            rep_pos: (p[2], p[3]),
            x_align: p[4],
            y_align: p[5],
            max_y_cnt: p[6],
            line_width: p[7],
            moji_cnt: p[8],
            moji_pos: (p[9], p[10]),
            moji_size: p[11],
            moji_space: (p[12], p[13]),
            moji_x_align: p[14],
            moji_y_align: p[15],
            moji_color: p[16],
            moji_hit_color: p[17],
            btn_action_no: p[20],
            open_anime_type: p[21],
            open_anime_time: p[22],
            close_anime_type: p[23],
            close_anime_time: p[24],
            decide_anime_type: p[25],
            decide_anime_time: p[26],
        })
    }
}

fn origin(anchor: i64, align: i64, span: i64) -> i64 {
    anchor.saturating_sub(match align {
        1 => span / 2,
        2 => span,
        _ => 0,
    })
}

/// Materialise the glyph positions once for drawing, hit bounds and saves.
/// READY prepares the whole label. The item's visibility gates START.
pub(super) fn layout(
    ctx: &CommandContext,
    text: &str,
    tmpl: &SelBtnTemplate,
    color: i64,
) -> (Vec<MwndGlyphState>, (i64, i64)) {
    let render = &ctx.tables.mwnd_render;
    let vertical = render.vertical_writing;
    let profile = ctx.font_cache.layout_profile();
    let size = tmpl.moji_size.max(1);
    let step = size.saturating_add(tmpl.moji_space.0).max(1);
    let pitch = size.saturating_add(tmpl.moji_space.1).max(1);
    let limit = tmpl.moji_cnt.max(0).saturating_mul(2);
    let mut glyphs = Vec::new();
    let (mut cursor, mut line, mut units) = (0i64, 0i64, 0i64);
    let mut longest = 0i64;
    for display in profile.chars(text) {
        let ch = display.ch;
        let columns = profile.columns(ch);
        let (advance, width) = if profile.uses_font_metrics(ch) {
            let px = ctx.font_cache.display_cell_width(ch, step).max(1);
            let cells = px.saturating_mul(2).saturating_add(step - 1) / step;
            (px, cells.max(1))
        } else {
            (
                match columns {
                    0 => 0,
                    1 => (step / 2).max(1),
                    _ => step,
                },
                columns,
            )
        };
        if limit > 0 && units > 0 && units.saturating_add(width) > limit && display.cluster_start {
            line = line.saturating_add(pitch);
            cursor = 0;
            units = 0;
        }
        let (x, y) = if vertical {
            (-line, cursor)
        } else {
            (cursor, line)
        };
        glyphs.push(MwndGlyphState {
            moji_type: 0,
            code: ch as u32 as i32,
            ch,
            x,
            y,
            size,
            moji_color_no: color,
            shadow_color_no: render.shadow_color,
            fuchi_color_no: render.fuchi_color,
            shadow: render.shadow_color >= 0,
            fuchi: render.fuchi_color >= 0,
            bold: false,
            reveal_index: glyphs.len() + 1,
            ruby: false,
            appeared: true,
            message_button: None,
        });
        units = units.saturating_add(width);
        cursor = cursor.saturating_add(advance);
        longest = longest.max(cursor.saturating_sub(tmpl.moji_space.0));
    }

    let cross = line.saturating_add(size);
    let (w, h) = if vertical {
        (cross, longest)
    } else {
        (longest, cross)
    };
    let x = origin(tmpl.moji_pos.0, tmpl.moji_x_align, w).saturating_add(if vertical {
        line
    } else {
        0
    });
    let y = origin(tmpl.moji_pos.1, tmpl.moji_y_align, h);
    for g in &mut glyphs {
        g.x = g.x.saturating_add(x);
        g.y = g.y.saturating_add(y);
    }
    (glyphs, (w.max(size), h.max(size)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_reveals_old_ready_labels_but_preserves_partial_native_visibility() {
        use crate::native_vm::runtime::globals::BtnSelectChoiceState;
        let mut ctx = CommandContext::new(".".into());
        let mut p = [0; 28];
        p[11] = 30;
        p[20..27].copy_from_slice(&[8, 1, 234, 2, 345, 3, 456]);
        ctx.globals.selbtn.saved_cur_param = Some(p);
        let (mut glyphs, _) = layout(&ctx, "保存", &SelBtnTemplate::default(), 0);
        glyphs[0].x = 123;
        glyphs[1].appeared = false;
        for visible in [false, true] {
            glyphs[0].appeared = visible;
            ctx.globals.selbtn.choices.push(BtnSelectChoiceState {
                item_type: 1,
                glyphs: glyphs.clone(),
                ..Default::default()
            });
        }
        let start = super::super::constants::elm_value::GLOBAL_SELBTN_START as u32;
        assert!(super::super::dispatch_selbtn_command(&mut ctx, start, &[]).unwrap());
        let state = &ctx.globals.selbtn;
        assert_eq!(state.choices[0].glyphs[0].x, 123);
        assert!(state.choices[0].glyphs.iter().all(|g| g.appeared));
        assert!(!state.choices[1].glyphs[1].appeared);
        assert_eq!((state.open_anime_type, state.open_anime_time), (1, 234));
        assert_eq!(
            (state.close_anime_time, state.decide_anime_time),
            (345, 456)
        );
    }

    #[test]
    fn full_half_and_vertical_cells_wrap_without_changing_source_indices() {
        let mut ctx = CommandContext::new(".".into());
        let t = SelBtnTemplate {
            moji_cnt: 2,
            moji_size: 20,
            moji_space: (2, 5),
            moji_pos: (100, 200),
            moji_x_align: 1,
            moji_y_align: 2,
            ..Default::default()
        };
        for vertical in [false, true] {
            ctx.tables.mwnd_render.vertical_writing = vertical;
            let (glyphs, size) = layout(&ctx, "A中B文", &t, 9);
            assert_eq!(glyphs.iter().map(|g| g.ch).collect::<String>(), "A中B文");
            assert!(glyphs.iter().all(|g| g.appeared && g.moji_color_no == 9));
            let pos = glyphs.iter().map(|g| (g.x, g.y)).collect::<Vec<_>>();
            if vertical {
                assert_eq!(size, (45, 42));
                assert_eq!(pos, [(103, 158), (103, 169), (103, 191), (78, 158)]);
            } else {
                assert_eq!(size, (42, 45));
                assert_eq!(pos, [(79, 155), (90, 155), (112, 155), (79, 180)]);
            }
        }
    }
}
