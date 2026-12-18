use std::ops::BitOr;

pub(super) const MAX_MATH_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Unsupported;

pub(super) type Parsed<T> = Result<T, Unsupported>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Traits(u8);

impl Traits {
    pub(super) const NONE: Self = Self(0);
    pub(super) const COMPOUND: Self = Self(1);
    pub(super) const LIMIT: Self = Self(1 << 1);
    pub(super) const FRACTION: Self = Self(1 << 2);
    pub(super) const TEXT_MODE: Self = Self(1 << 3);
    pub(super) const OPERATOR: Self = Self(1 << 4);
    pub(super) const RADICAL: Self = Self(1 << 5);

    pub(super) const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub(super) const fn only(self, mask: Self) -> Self {
        Self(self.0 & mask.0)
    }

    #[must_use]
    pub(super) const fn without(self, mask: Self) -> Self {
        Self(self.0 & !mask.0)
    }

    #[must_use]
    pub(super) const fn with(self, mask: Self, enabled: bool) -> Self {
        if enabled {
            Self(self.0 | mask.0)
        } else {
            self.without(mask)
        }
    }
}

impl BitOr for Traits {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stacking {
    Ratio,
    Binomial,
}

#[derive(Clone, Debug, Default)]
pub(super) struct MathValue {
    pub(super) text: String,
    pub(super) atoms: usize,
    pub(super) traits: Traits,
    pub(super) infix: Option<Stacking>,
}

impl MathValue {
    pub(super) fn atom(text: impl Into<String>) -> Self {
        Self::traited(text, Traits::NONE)
    }

    pub(super) fn traited(text: impl Into<String>, traits: Traits) -> Self {
        Self {
            text: text.into(),
            atoms: 1,
            traits,
            infix: None,
        }
    }

    pub(super) fn blank(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub(super) fn spaced(symbol: &str) -> Self {
        Self {
            text: format!(" {symbol} "),
            traits: Traits::COMPOUND,
            ..Self::default()
        }
    }

    pub(super) fn infix(stacking: Stacking) -> Self {
        Self {
            infix: Some(stacking),
            ..Self::default()
        }
    }

    pub(super) const fn is(&self, traits: Traits) -> bool {
        self.traits.contains(traits)
    }
}

pub(super) fn combine(
    stacking: Stacking,
    upper: &MathValue,
    lower: &MathValue,
) -> Parsed<MathValue> {
    if upper.text.is_empty() || lower.text.is_empty() {
        return Err(Unsupported);
    }
    Ok(match stacking {
        Stacking::Binomial => MathValue::atom(format!("C({}, {})", upper.text, lower.text)),
        Stacking::Ratio => MathValue::traited(
            format!("{}/{}", grouped_fraction(upper), grouped_fraction(lower)),
            Traits::COMPOUND | Traits::FRACTION,
        ),
    })
}

pub(super) fn grouped_fraction(value: &MathValue) -> String {
    let wide_text = value.is(Traits::TEXT_MODE) && value.text.chars().count() > 1;
    if value.is(Traits::COMPOUND) || value.atoms > 1 || wide_text {
        format!("({})", value.text)
    } else {
        value.text.clone()
    }
}
