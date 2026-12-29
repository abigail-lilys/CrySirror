// SPDX-License-Identifier: MPL-2.0
//! Style values and enums. Discriminants are Yoga's C enum values.

macro_rules! yoga_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident = $n:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
        #[repr(i32)]
        pub enum $name {
            #[default]
            $($v = $n),*
        }

        impl $name {
            /// The variant with Yoga value `n`, if any.
            pub fn from_i32(n: i32) -> Option<Self> {
                match n {
                    $($n => Some(Self::$v),)*
                    _ => None,
                }
            }
        }
    };
}

yoga_enum!(Align { Auto = 0, FlexStart = 1, Center = 2, FlexEnd = 3, Stretch = 4, Baseline = 5, SpaceBetween = 6, SpaceAround = 7 });
yoga_enum!(Direction { Inherit = 0, Ltr = 1, Rtl = 2 });
yoga_enum!(Display { Flex = 0, None = 1 });
yoga_enum!(Edge { Left = 0, Top = 1, Right = 2, Bottom = 3, Start = 4, End = 5, Horizontal = 6, Vertical = 7, All = 8 });
yoga_enum!(FlexDirection { Column = 0, ColumnReverse = 1, Row = 2, RowReverse = 3 });
yoga_enum!(Justify { FlexStart = 0, Center = 1, FlexEnd = 2, SpaceBetween = 3, SpaceAround = 4, SpaceEvenly = 5 });
yoga_enum!(MeasureMode { Undefined = 0, Exactly = 1, AtMost = 2 });
yoga_enum!(NodeType { Default = 0, Text = 1 });
yoga_enum!(Overflow { Visible = 0, Hidden = 1, Scroll = 2 });
yoga_enum!(PositionType { Relative = 0, Absolute = 1 });
yoga_enum!(Unit { Undefined = 0, Point = 1, Percent = 2, Auto = 3 });
yoga_enum!(Wrap { NoWrap = 0, Wrap = 1, WrapReverse = 2 });

/// A length with its unit (Yoga `YGValue`).
#[derive(Clone, Copy, Debug)]
pub struct Value {
    pub value: f32,
    pub unit: Unit,
}

impl Value {
    pub const UNDEFINED: Self = Self { value: f32::NAN, unit: Unit::Undefined };
    pub const AUTO: Self = Self { value: f32::NAN, unit: Unit::Auto };
    pub const ZERO: Self = Self { value: 0.0, unit: Unit::Point };

    /// Points; NaN becomes undefined as in Yoga's setters.
    pub fn point(v: f32) -> Self {
        if v.is_nan() { Self::UNDEFINED } else { Self { value: v, unit: Unit::Point } }
    }

    pub fn percent(v: f32) -> Self {
        if v.is_nan() { Self::UNDEFINED } else { Self { value: v, unit: Unit::Percent } }
    }

    pub fn is_defined(&self) -> bool {
        self.unit != Unit::Undefined
    }

    /// `YGResolveValue`: points, a percentage of `parent`, NaN otherwise.
    pub fn resolve(&self, parent: f32) -> f32 {
        match self.unit {
            Unit::Point => self.value,
            Unit::Percent => self.value * parent / 100.0,
            Unit::Undefined | Unit::Auto => f32::NAN,
        }
    }

    /// `YGResolveValueMargin`: auto margins resolve to 0.
    pub(crate) fn resolve_margin(&self, parent: f32) -> f32 {
        if self.unit == Unit::Auto { 0.0 } else { self.resolve(parent) }
    }

    /// `YGValueEqual`.
    pub fn same(&self, other: &Self) -> bool {
        self.unit == other.unit && (self.unit == Unit::Undefined || (self.value.is_nan() && other.value.is_nan()) || self.value == other.value)
    }
}

impl Default for Value {
    fn default() -> Self {
        Self::UNDEFINED
    }
}

/// Node style (Yoga `YGStyle`).
#[derive(Clone, Debug)]
pub struct Style {
    pub direction: Direction,
    pub flex_direction: FlexDirection,
    pub justify_content: Justify,
    pub align_content: Align,
    pub align_items: Align,
    pub align_self: Align,
    pub position_type: PositionType,
    pub flex_wrap: Wrap,
    pub overflow: Overflow,
    pub display: Display,
    pub flex: f32,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Value,
    /// Indexed by [`Edge`].
    pub margin: [Value; 9],
    pub position: [Value; 9],
    pub padding: [Value; 9],
    pub border: [Value; 9],
    /// Width, height.
    pub dimensions: [Value; 2],
    pub min_dimensions: [Value; 2],
    pub max_dimensions: [Value; 2],
    pub aspect_ratio: f32,
    /// Between columns, between rows. Unit::Auto is no gap.
    pub gap: [Value; 2],
}

impl Style {
    /// Defaults; web defaults use row direction and stretched lines.
    pub fn new(web: bool) -> Self {
        Self {
            direction: Direction::Inherit,
            flex_direction: if web { FlexDirection::Row } else { FlexDirection::Column },
            justify_content: Justify::FlexStart,
            align_content: if web { Align::Stretch } else { Align::FlexStart },
            align_items: Align::Stretch,
            align_self: Align::Auto,
            position_type: PositionType::Relative,
            flex_wrap: Wrap::NoWrap,
            overflow: Overflow::Visible,
            display: Display::Flex,
            flex: f32::NAN,
            flex_grow: f32::NAN,
            flex_shrink: f32::NAN,
            flex_basis: Value::AUTO,
            margin: [Value::UNDEFINED; 9],
            position: [Value::UNDEFINED; 9],
            padding: [Value::UNDEFINED; 9],
            border: [Value::UNDEFINED; 9],
            dimensions: [Value::AUTO; 2],
            min_dimensions: [Value::UNDEFINED; 2],
            max_dimensions: [Value::UNDEFINED; 2],
            aspect_ratio: f32::NAN,
            gap: [Value::UNDEFINED; 2],
        }
    }

    /// Field-wise equality with Yoga's NaN-aware float comparison.
    pub fn same(&self, o: &Self) -> bool {
        let f = |a: f32, b: f32| (a.is_nan() && b.is_nan()) || a == b;
        let v = |a: &[Value], b: &[Value]| a.iter().zip(b).all(|(x, y)| x.same(y));
        self.direction == o.direction
            && self.flex_direction == o.flex_direction
            && self.justify_content == o.justify_content
            && self.align_content == o.align_content
            && self.align_items == o.align_items
            && self.align_self == o.align_self
            && self.position_type == o.position_type
            && self.flex_wrap == o.flex_wrap
            && self.overflow == o.overflow
            && self.display == o.display
            && f(self.flex, o.flex)
            && f(self.flex_grow, o.flex_grow)
            && f(self.flex_shrink, o.flex_shrink)
            && self.flex_basis.same(&o.flex_basis)
            && v(&self.margin, &o.margin)
            && v(&self.position, &o.position)
            && v(&self.padding, &o.padding)
            && v(&self.border, &o.border)
            && v(&self.dimensions, &o.dimensions)
            && v(&self.min_dimensions, &o.min_dimensions)
            && v(&self.max_dimensions, &o.max_dimensions)
            && f(self.aspect_ratio, o.aspect_ratio)
            && v(&self.gap, &o.gap)
    }

    /// CSS-like summary of the non-default properties.
    pub(crate) fn describe(&self) -> String {
        use std::fmt::Write;
        let mut s = String::new();
        let d = Style::new(false);
        let val = |v: &Value| match v.unit {
            Unit::Point => format!("{}px", v.value),
            Unit::Percent => format!("{}%", v.value),
            Unit::Auto => "auto".into(),
            Unit::Undefined => "undefined".into(),
        };
        if self.flex_direction != d.flex_direction {
            let _ = write!(s, "flex-direction: {:?}; ", self.flex_direction);
        }
        if self.justify_content != d.justify_content {
            let _ = write!(s, "justify-content: {:?}; ", self.justify_content);
        }
        if self.align_items != d.align_items {
            let _ = write!(s, "align-items: {:?}; ", self.align_items);
        }
        if self.align_content != d.align_content {
            let _ = write!(s, "align-content: {:?}; ", self.align_content);
        }
        if self.align_self != d.align_self {
            let _ = write!(s, "align-self: {:?}; ", self.align_self);
        }
        for (name, v) in [("flex-grow", self.flex_grow), ("flex-shrink", self.flex_shrink), ("flex", self.flex), ("aspect-ratio", self.aspect_ratio)] {
            if !v.is_nan() {
                let _ = write!(s, "{name}: {v}; ");
            }
        }
        if self.flex_basis.unit != Unit::Auto {
            let _ = write!(s, "flex-basis: {}; ", val(&self.flex_basis));
        }
        if self.flex_wrap != d.flex_wrap {
            let _ = write!(s, "flex-wrap: {:?}; ", self.flex_wrap);
        }
        if self.overflow != d.overflow {
            let _ = write!(s, "overflow: {:?}; ", self.overflow);
        }
        if self.display != d.display {
            let _ = write!(s, "display: {:?}; ", self.display);
        }
        if self.position_type != d.position_type {
            let _ = write!(s, "position: {:?}; ", self.position_type);
        }
        let edges = ["left", "top", "right", "bottom", "start", "end", "horizontal", "vertical", "all"];
        for (prop, arr) in [("margin", &self.margin), ("padding", &self.padding), ("border", &self.border), ("position", &self.position)] {
            for (i, v) in arr.iter().enumerate() {
                if v.is_defined() {
                    let _ = write!(s, "{prop}-{}: {}; ", edges[i], val(v));
                }
            }
        }
        for (i, name) in ["width", "height"].iter().enumerate() {
            for (prefix, v) in [("", &self.dimensions[i]), ("min-", &self.min_dimensions[i]), ("max-", &self.max_dimensions[i])] {
                if v.unit != Unit::Undefined && !(prefix.is_empty() && v.unit == Unit::Auto) {
                    let _ = write!(s, "{prefix}{name}: {}; ", val(v));
                }
            }
        }
        s.trim_end().to_owned()
    }
}

impl Default for Style {
    fn default() -> Self {
        Self::new(false)
    }
}
