// SPDX-License-Identifier: MPL-2.0
//! A script may format numbers into its shader source on every draw. Keep
//! control flow and the rest of the shader fixed in the native library.
use super::*;

const PREFIX: &str = "crs_canvas_literal_";
const LIMIT: usize = 64;

/// Uniform values owned by the compiled source, never by the script's bindings.
#[derive(Default)]
pub struct ConsoleLiterals(Vec<u32>);

impl ConsoleLiterals {
    /// Return the raw components of a generated vec4, or None for user uniforms.
    pub fn words(&self, name: &str) -> Option<&[u32]> {
        let i = name
            .strip_prefix(PREFIX)?
            .parse::<usize>()
            .ok()?
            .checked_mul(4)?;
        (i < self.0.len()).then(|| &self.0[i..(i + 4).min(self.0.len())])
    }

    pub(super) fn lift(&mut self, body: &mut [Tok]) -> Result<()> {
        let mut depth = 0usize;
        for t in body {
            match t {
                Tok::Punct(s) if s == "{" => depth += 1,
                Tok::Punct(s) if s == "}" => depth = depth.saturating_sub(1),
                // Preserve integers, array bounds, global constants and directives.
                Tok::Num(n)
                    if depth > 0
                        && n.contains(['.', 'e', 'E'])
                        && !n.starts_with("0x")
                        && !n.starts_with("0X") =>
                {
                    let v: f32 = n
                        .trim_end_matches(['f', 'F'])
                        .parse()
                        .context("Canvas float")?;
                    ensure!(v.is_finite(), "non-finite Canvas literal");
                    let i = self.0.len();
                    ensure!(i < LIMIT, "more than {LIMIT} dynamic Canvas literals");
                    self.0.push(v.to_bits());
                    let component = ["x", "y", "z", "w"][i % 4];
                    *t = Tok::Ident(format!("{PREFIX}{}.{component}", i / 4));
                }
                _ => (),
            }
        }
        Ok(())
    }

    pub(super) fn declare(&self, shared: &mut Shared) -> Result<()> {
        ensure!(!self.0.is_empty(), "no dynamic Canvas float literals");
        for i in 0..self.0.len().div_ceil(4) {
            shared
                .uniforms
                .push((format!("{PREFIX}{i}"), "vec4".into(), 1));
        }
        Ok(())
    }
}

/// Lower a pair for a native template. Compile the original pair first to
/// validate its types. Expressions requiring compile-time constants can
/// still be cooked as exact pairs when lifting would make them invalid.
pub fn translate_console_variant(
    vertex: &str,
    fragment: &str,
) -> Result<(Program, ConsoleLiterals)> {
    ensure!(
        !vertex.contains(PREFIX) && !fragment.contains(PREFIX),
        "reserved Canvas literal identifier"
    );
    let mut values = ConsoleLiterals::default();
    let program = translate_inner(vertex, fragment, true, Some(&mut values))?;
    Ok((program, values))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VS: &str = "attribute vec2 a_pos; void main(){gl_Position=vec4(a_pos,0.0,1.0);}";
    #[test]
    fn numeric_variants_share_code_and_parameter_order_across_stages() {
        let fs = "precision mediump float; uniform float u; void main(){gl_FragColor=vec4(0.125,u,0.0,1.0);}";
        let (a, x) = translate_console_variant(VS, fs).unwrap();
        let (b, y) = translate_console_variant(VS, &fs.replace("0.125", "7.5e-1")).unwrap();
        assert_eq!(a.vertex_wgsl, b.vertex_wgsl);
        assert_eq!(a.fragment_wgsl, b.fragment_wgsl);
        assert_eq!(a.uniforms, b.uniforms);
        assert_eq!(
            x.words("crs_canvas_literal_0").unwrap()[2],
            0.125f32.to_bits()
        );
        assert_eq!(
            y.words("crs_canvas_literal_0").unwrap()[2],
            0.75f32.to_bits()
        );
        assert_eq!(
            y.words("crs_canvas_literal_1"),
            Some([1f32.to_bits()].as_slice())
        );
        assert_eq!(x.words("u"), None);
        assert_eq!(x.words("crs_canvas_literal_18446744073709551615"), None);
        let (other, _) = translate_console_variant(VS, &fs.replace("0.125", "sin(0.125)")).unwrap();
        assert_ne!(a.fragment_wgsl, other.fragment_wgsl);
    }
}
