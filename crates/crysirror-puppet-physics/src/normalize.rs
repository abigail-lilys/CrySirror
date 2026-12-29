// SPDX-License-Identifier: MPL-2.0
//! Parameter ranges to unit ranges and back, as the puppet runtimes do it.

/// `value` to -1..1 about `default`: each side scales by its own half of
/// the range (`crysirror-puppet` rig pendulum inputs). Not clamped.
pub fn about_default(value: f32, min: f32, default: f32, max: f32) -> f32 {
    if value >= default {
        (value - default) / (max - default).max(1e-6)
    } else {
        (value - default) / (default - min).max(1e-6)
    }
}

/// The inverse of [`about_default`] for `s` in -1..1.
pub fn from_about_default(s: f32, min: f32, default: f32, max: f32) -> f32 {
    if s >= 0. { default + s * (max - default) } else { default + s * (default - min) }
}

/// A target range of a normalisation (`physics3.json` `Normalization`).
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Range {
    pub minimum: f64,
    pub maximum: f64,
    pub default: f64,
}

/// Cubism 4 `normalizeParameterValue` of the Web Framework build: the
/// parameter is clamped to its range and mapped about the range's middle
/// (not the parameter default) onto `n`, each side separately; the result
/// is negated unless `inverted`.
pub fn about_middle(value: f64, min: f64, max: f64, n: Range, inverted: bool) -> f64 {
    let max_value = max.max(min);
    let mut value = value;
    if max_value < value {
        value = max_value;
    }
    let min_value = max.min(min);
    if min_value > value {
        value = min_value;
    }
    let (min_norm, max_norm, middle_norm) = (n.minimum.min(n.maximum), n.minimum.max(n.maximum), n.default);
    let middle = min_value + (max_value.max(min_value) - max_value.min(min_value)).abs() / 2.;
    let p = value - middle;
    let mut result = 0.;
    if p > 0. {
        let (nl, pl) = (max_norm - middle_norm, max_value - middle);
        if pl != 0. {
            result = p * (nl / pl) + middle_norm;
        }
    } else if p < 0. {
        let (nl, pl) = (min_norm - middle_norm, min_value - middle);
        if pl != 0. {
            result = p * (nl / pl) + middle_norm;
        }
    } else if p == 0. {
        result = middle_norm;
    }
    if inverted { result } else { -result }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn about_default_scales_each_side() {
        assert_eq!(about_default(10., -30., 0., 10.), 1.);
        assert_eq!(about_default(-15., -30., 0., 10.), -0.5);
        assert_eq!(from_about_default(-0.5, -30., 0., 10.), -15.);
        assert_eq!(from_about_default(1., -30., 0., 10.), 10.);
    }
    #[test]
    fn about_middle_negates_unless_inverted() {
        let n = Range { minimum: -10., maximum: 10., default: 0. };
        assert_eq!(about_middle(30., -30., 30., n, true), 10.);
        assert_eq!(about_middle(30., -30., 30., n, false), -10.);
        assert_eq!(about_middle(99., -30., 30., n, true), 10.);
        // The middle of 0..10 is 5, not the parameter default.
        assert_eq!(about_middle(5., 0., 10., n, true), 0.);
    }
}
