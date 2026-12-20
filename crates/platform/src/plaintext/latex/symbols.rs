use std::collections::HashMap;
use std::sync::LazyLock;

use super::value::{MathValue, Traits};

#[derive(Clone, Copy)]
pub(super) enum Named {
    Spacing(&'static str),
    Operator(&'static str),
    Limits(&'static str),
}

impl Named {
    pub(super) fn value(self) -> MathValue {
        match self {
            Self::Spacing(text) => MathValue::blank(text),
            Self::Operator(text) => MathValue::traited(text, Traits::OPERATOR),
            Self::Limits(text) => MathValue::traited(text, Traits::OPERATOR | Traits::LIMIT),
        }
    }
}

type Table<V> = LazyLock<HashMap<&'static str, V>>;

const SUPERSCRIPT_SOURCE: &str = "ABDEGHIJKLMNOPRTUVW0123456789+-=()∘°′*⊤abcdefghijklmnoprstuvwxyz";
const SUPERSCRIPT_GLYPHS: &str = "ᴬᴮᴰᴱᴳᴴᴵᴶᴷᴸᴹᴺᴼᴾᴿᵀᵁⱽᵂ⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾°°′*ᵀᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻ";
const SUBSCRIPT_SOURCE: &str = "0123456789+-=()aehijklmnoprstuvx";
const SUBSCRIPT_GLYPHS: &str = "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓ";

static SYMBOLS: Table<&'static str> = LazyLock::new(|| {
    HashMap::from([
        ("alpha", "α"),
        ("beta", "β"),
        ("gamma", "γ"),
        ("Gamma", "Γ"),
        ("delta", "δ"),
        ("Delta", "Δ"),
        ("epsilon", "ε"),
        ("varepsilon", "ϵ"),
        ("zeta", "ζ"),
        ("eta", "η"),
        ("iota", "ι"),
        ("kappa", "κ"),
        ("nu", "ν"),
        ("xi", "ξ"),
        ("Xi", "Ξ"),
        ("rho", "ρ"),
        ("varrho", "ϱ"),
        ("tau", "τ"),
        ("upsilon", "υ"),
        ("Upsilon", "Υ"),
        ("chi", "χ"),
        ("psi", "ψ"),
        ("Psi", "Ψ"),
        ("varphi", "ϕ"),
        ("vartheta", "ϑ"),
        ("varpi", "ϖ"),
        ("varsigma", "ς"),
        ("theta", "θ"),
        ("Theta", "Θ"),
        ("lambda", "λ"),
        ("Lambda", "Λ"),
        ("mu", "μ"),
        ("pi", "π"),
        ("Pi", "Π"),
        ("sigma", "σ"),
        ("Sigma", "Σ"),
        ("phi", "φ"),
        ("Phi", "Φ"),
        ("omega", "ω"),
        ("Omega", "Ω"),
        ("colon", ":"),
        ("langle", "⟨"),
        ("rangle", "⟩"),
        ("lvert", "|"),
        ("rvert", "|"),
        ("lVert", "‖"),
        ("rVert", "‖"),
        ("infty", "∞"),
        ("partial", "∂"),
        ("nabla", "∇"),
        ("forall", "∀"),
        ("exists", "∃"),
        ("therefore", "∴"),
        ("because", "∵"),
        ("cdots", "…"),
        ("dots", "…"),
        ("ldots", "…"),
        ("emptyset", "∅"),
        ("varnothing", "∅"),
        ("top", "⊤"),
        ("bot", "⊥"),
        ("neg", "¬"),
        ("lnot", "¬"),
        ("nexists", "∄"),
        ("complement", "∁"),
        ("ell", "ℓ"),
        ("hbar", "ℏ"),
        ("hslash", "ℏ"),
        ("aleph", "ℵ"),
        ("beth", "ℶ"),
        ("Re", "ℜ"),
        ("Im", "ℑ"),
        ("wp", "℘"),
        ("angle", "∠"),
        ("measuredangle", "∡"),
        ("triangle", "△"),
        ("square", "□"),
        ("Box", "□"),
        ("blacksquare", "■"),
        ("lozenge", "◊"),
        ("bigstar", "★"),
        ("prime", "′"),
        ("vdots", "⋮"),
        ("ddots", "⋱"),
        ("cdotp", "·"),
        ("dotsc", "…"),
        ("dotsb", "⋯"),
        ("dotsm", "⋯"),
        ("dotsi", "⋯"),
        ("dagger", "†"),
        ("ddagger", "‡"),
        ("degree", "°"),
        ("backslash", "\\"),
        ("omicron", "ο"),
        ("varkappa", "ϰ"),
        ("digamma", "ϝ"),
        ("checkmark", "✓"),
        ("sharp", "♯"),
        ("flat", "♭"),
        ("natural", "♮"),
        ("S", "§"),
        ("P", "¶"),
        ("copyright", "©"),
        ("pounds", "£"),
        ("lfloor", "⌊"),
        ("rfloor", "⌋"),
        ("lceil", "⌈"),
        ("rceil", "⌉"),
        ("lbrace", "{"),
        ("rbrace", "}"),
        ("lbrack", "["),
        ("rbrack", "]"),
        ("vert", "|"),
        ("Vert", "‖"),
    ])
});

static RELATIONS: Table<&'static str> = LazyLock::new(|| {
    HashMap::from([
        ("times", "×"),
        ("cdot", "·"),
        ("pm", "±"),
        ("mp", "∓"),
        ("div", "÷"),
        ("neq", "≠"),
        ("leq", "≤"),
        ("geq", "≥"),
        ("le", "≤"),
        ("ge", "≥"),
        ("approx", "≈"),
        ("rightarrow", "→"),
        ("to", "→"),
        ("implies", "⇒"),
        ("iff", "⟺"),
        ("leftarrow", "←"),
        ("leftrightarrow", "↔"),
        ("Rightarrow", "⇒"),
        ("Leftarrow", "⇐"),
        ("Leftrightarrow", "⟺"),
        ("in", "∈"),
        ("notin", "∉"),
        ("subseteq", "⊆"),
        ("supseteq", "⊇"),
        ("subset", "⊂"),
        ("supset", "⊃"),
        ("cup", "∪"),
        ("cap", "∩"),
        ("longrightarrow", "→"),
        ("Longrightarrow", "⇒"),
        ("longleftarrow", "←"),
        ("Longleftarrow", "⇐"),
        ("longleftrightarrow", "↔"),
        ("Longleftrightarrow", "⟺"),
        ("mapsto", "↦"),
        ("longmapsto", "↦"),
        ("uparrow", "↑"),
        ("downarrow", "↓"),
        ("Uparrow", "⇑"),
        ("Downarrow", "⇓"),
        ("updownarrow", "↕"),
        ("nearrow", "↗"),
        ("searrow", "↘"),
        ("nwarrow", "↖"),
        ("swarrow", "↙"),
        ("gets", "←"),
        ("impliedby", "⇐"),
        ("rightleftharpoons", "⇌"),
        ("leftrightharpoons", "⇋"),
        ("hookrightarrow", "↪"),
        ("hookleftarrow", "↩"),
        ("twoheadrightarrow", "↠"),
        ("leadsto", "⇝"),
        ("rightharpoonup", "⇀"),
        ("leftharpoonup", "↼"),
        ("ne", "≠"),
        ("equiv", "≡"),
        ("sim", "∼"),
        ("simeq", "≃"),
        ("cong", "≅"),
        ("propto", "∝"),
        ("ll", "≪"),
        ("gg", "≫"),
        ("lt", "<"),
        ("gt", ">"),
        ("leqslant", "≤"),
        ("geqslant", "≥"),
        ("leqq", "≦"),
        ("geqq", "≧"),
        ("nleq", "≰"),
        ("ngeq", "≱"),
        ("mid", "∣"),
        ("nmid", "∤"),
        ("perp", "⊥"),
        ("parallel", "∥"),
        ("coloneqq", ":="),
        ("triangleq", "≜"),
        ("subsetneq", "⊊"),
        ("supsetneq", "⊋"),
        ("nsubseteq", "⊈"),
        ("ni", "∋"),
        ("asymp", "≍"),
        ("doteq", "≐"),
        ("approxeq", "≊"),
        ("prec", "≺"),
        ("succ", "≻"),
        ("preceq", "⪯"),
        ("succeq", "⪰"),
        ("vdash", "⊢"),
        ("models", "⊨"),
        ("circ", "∘"),
        ("ast", "∗"),
        ("star", "⋆"),
        ("bullet", "∙"),
        ("oplus", "⊕"),
        ("ominus", "⊖"),
        ("otimes", "⊗"),
        ("odot", "⊙"),
        ("setminus", "∖"),
        ("land", "∧"),
        ("lor", "∨"),
        ("wedge", "∧"),
        ("vee", "∨"),
        ("sqcup", "⊔"),
        ("sqcap", "⊓"),
        ("uplus", "⊎"),
        ("diamond", "⋄"),
    ])
});

static NEGATED_RELATIONS: Table<&'static str> = LazyLock::new(|| {
    HashMap::from([
        ("=", "≠"),
        ("∈", "∉"),
        ("≡", "≢"),
        ("<", "≮"),
        (">", "≯"),
        ("≤", "≰"),
        ("≥", "≱"),
        ("⊂", "⊄"),
        ("⊃", "⊅"),
        ("⊆", "⊈"),
        ("⊇", "⊉"),
        ("∼", "≁"),
        ("≅", "≇"),
        ("≃", "≄"),
        ("≈", "≉"),
        ("∣", "∤"),
        ("∥", "∦"),
        ("∋", "∌"),
        ("→", "↛"),
        ("⇒", "⇏"),
    ])
});

static DECORATIONS: Table<&'static str> = LazyLock::new(|| {
    HashMap::from([
        ("overline", "\u{304}"),
        ("widehat", "\u{302}"),
        ("widetilde", "\u{303}"),
        ("vec", "\u{20d7}"),
        ("bar", "\u{304}"),
        ("dot", "\u{307}"),
        ("ddot", "\u{308}"),
        ("hat", "\u{302}"),
        ("tilde", "\u{303}"),
        ("underline", "\u{332}"),
        ("cancel", "\u{338}"),
        ("check", "\u{30c}"),
        ("breve", "\u{306}"),
        ("acute", "\u{301}"),
        ("grave", "\u{300}"),
        ("mathring", "\u{30a}"),
        ("overrightarrow", "\u{20d7}"),
        ("overleftarrow", "\u{20d6}"),
    ])
});

static NAMED: Table<Named> = LazyLock::new(|| {
    HashMap::from([
        ("displaystyle", Named::Spacing("")),
        ("textstyle", Named::Spacing("")),
        ("scriptstyle", Named::Spacing("")),
        ("scriptscriptstyle", Named::Spacing("")),
        ("nonumber", Named::Spacing("")),
        ("notag", Named::Spacing("")),
        ("quad", Named::Spacing(" ")),
        ("qquad", Named::Spacing(" ")),
        ("enspace", Named::Spacing(" ")),
        ("medspace", Named::Spacing(" ")),
        ("thickspace", Named::Spacing(" ")),
        ("space", Named::Spacing(" ")),
        ("thinspace", Named::Spacing("")),
        ("negthinspace", Named::Spacing("")),
        ("negmedspace", Named::Spacing("")),
        ("negthickspace", Named::Spacing("")),
        ("sum", Named::Limits("∑")),
        ("prod", Named::Limits("∏")),
        ("coprod", Named::Limits("∐")),
        ("bigcup", Named::Limits("⋃")),
        ("bigcap", Named::Limits("⋂")),
        ("bigoplus", Named::Limits("⨁")),
        ("bigotimes", Named::Limits("⨂")),
        ("bigodot", Named::Limits("⨀")),
        ("bigsqcup", Named::Limits("⨆")),
        ("bigvee", Named::Limits("⋁")),
        ("bigwedge", Named::Limits("⋀")),
        ("biguplus", Named::Limits("⨄")),
        ("lim", Named::Limits("lim")),
        ("limsup", Named::Limits("lim sup")),
        ("liminf", Named::Limits("lim inf")),
        ("max", Named::Limits("max")),
        ("min", Named::Limits("min")),
        ("sup", Named::Limits("sup")),
        ("inf", Named::Limits("inf")),
        ("det", Named::Limits("det")),
        ("gcd", Named::Limits("gcd")),
        ("Pr", Named::Limits("Pr")),
        ("int", Named::Operator("∫")),
        ("oint", Named::Operator("∮")),
        ("iint", Named::Operator("∬")),
        ("iiint", Named::Operator("∭")),
        ("oiint", Named::Operator("∯")),
        ("sin", Named::Operator("sin")),
        ("cos", Named::Operator("cos")),
        ("tan", Named::Operator("tan")),
        ("cot", Named::Operator("cot")),
        ("sec", Named::Operator("sec")),
        ("csc", Named::Operator("csc")),
        ("sinh", Named::Operator("sinh")),
        ("cosh", Named::Operator("cosh")),
        ("tanh", Named::Operator("tanh")),
        ("coth", Named::Operator("coth")),
        ("arcsin", Named::Operator("arcsin")),
        ("arccos", Named::Operator("arccos")),
        ("arctan", Named::Operator("arctan")),
        ("log", Named::Operator("log")),
        ("ln", Named::Operator("ln")),
        ("lg", Named::Operator("lg")),
        ("exp", Named::Operator("exp")),
        ("arg", Named::Operator("arg")),
        ("deg", Named::Operator("deg")),
        ("dim", Named::Operator("dim")),
        ("ker", Named::Operator("ker")),
        ("hom", Named::Operator("hom")),
        ("bmod", Named::Operator("mod")),
        ("mod", Named::Operator("mod")),
    ])
});

static SUPERSCRIPTS: LazyLock<HashMap<char, char>> = LazyLock::new(|| {
    SUPERSCRIPT_SOURCE
        .chars()
        .zip(SUPERSCRIPT_GLYPHS.chars())
        .collect()
});

static SUBSCRIPTS: LazyLock<HashMap<char, char>> = LazyLock::new(|| {
    SUBSCRIPT_SOURCE
        .chars()
        .zip(SUBSCRIPT_GLYPHS.chars())
        .collect()
});

pub(super) fn symbol(name: &str) -> Option<&'static str> {
    SYMBOLS.get(name).copied()
}

pub(super) fn relation(name: &str) -> Option<&'static str> {
    RELATIONS.get(name).copied()
}

pub(super) fn negated_relation(symbol: &str) -> Option<&'static str> {
    NEGATED_RELATIONS.get(symbol).copied()
}

pub(super) fn decoration(name: &str) -> Option<&'static str> {
    DECORATIONS.get(name).copied()
}

pub(super) fn named(name: &str) -> Option<Named> {
    NAMED.get(name).copied()
}

pub(super) fn superscript(ch: char) -> Option<char> {
    SUPERSCRIPTS.get(&ch).copied()
}

pub(super) fn subscript(ch: char) -> Option<char> {
    SUBSCRIPTS.get(&ch).copied()
}
