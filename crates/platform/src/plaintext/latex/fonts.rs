#[derive(Clone, Copy)]
pub(super) enum Font {
    Bold,
    DoubleStruck,
    Calligraphic,
    Fraktur,
}

const DOUBLE_STRUCK: [&str; 2] = ["𝔸𝔹ℂ𝔻𝔼𝔽𝔾ℍ𝕀𝕁𝕂𝕃𝕄ℕ𝕆ℙℚℝ𝕊𝕋𝕌𝕍𝕎𝕏𝕐ℤ", "𝕒𝕓𝕔𝕕𝕖𝕗𝕘𝕙𝕚𝕛𝕜𝕝𝕞𝕟𝕠𝕡𝕢𝕣𝕤𝕥𝕦𝕧𝕨𝕩𝕪𝕫"];
const CALLIGRAPHIC: [&str; 2] = ["𝒜ℬ𝒞𝒟ℰℱ𝒢ℋℐ𝒥𝒦ℒℳ𝒩𝒪𝒫𝒬ℛ𝒮𝒯𝒰𝒱𝒲𝒳𝒴𝒵", "𝒶𝒷𝒸𝒹𝑒𝒻𝑔𝒽𝒾𝒿𝓀𝓁𝓂𝓃𝑜𝓅𝓆𝓇𝓈𝓉𝓊𝓋𝓌𝓍𝓎𝓏"];
const FRAKTUR: [&str; 2] = ["𝔄𝔅ℭ𝔇𝔈𝔉𝔊ℌℑ𝔍𝔎𝔏𝔐𝔑𝔒𝔓𝔔ℜ𝔖𝔗𝔘𝔙𝔚𝔛𝔜ℨ", "𝔞𝔟𝔠𝔡𝔢𝔣𝔤𝔥𝔦𝔧𝔨𝔩𝔪𝔫𝔬𝔭𝔮𝔯𝔰𝔱𝔲𝔳𝔴𝔵𝔶𝔷"];

impl Font {
    pub(super) fn named(name: &str) -> Option<Self> {
        match name {
            "mathbf" | "boldsymbol" | "bm" | "pmb" => Some(Self::Bold),
            "mathbb" => Some(Self::DoubleStruck),
            "mathcal" | "mathscr" => Some(Self::Calligraphic),
            "mathfrak" => Some(Self::Fraktur),
            _ => None,
        }
    }

    fn glyph(self, ch: char) -> Option<char> {
        match self {
            Self::Bold => bold(ch),
            Self::DoubleStruck => lettered(DOUBLE_STRUCK, ch),
            Self::Calligraphic => lettered(CALLIGRAPHIC, ch),
            Self::Fraktur => lettered(FRAKTUR, ch),
        }
    }
}

pub(super) fn map_font(font: Font, content: &str) -> String {
    content
        .chars()
        .map(|ch| font.glyph(ch).unwrap_or(ch))
        .collect()
}

fn bold(ch: char) -> Option<char> {
    let (base, first) = match ch {
        'A'..='Z' => (0x1_D400, 'A'),
        'a'..='z' => (0x1_D41A, 'a'),
        '0'..='9' => (0x1_D7CE, '0'),
        _ => return None,
    };
    char::from_u32(base + u32::from(ch) - u32::from(first))
}

fn lettered([upper, lower]: [&str; 2], ch: char) -> Option<char> {
    let (letters, first) = match ch {
        'A'..='Z' => (upper, 'A'),
        'a'..='z' => (lower, 'a'),
        _ => return None,
    };
    letters
        .chars()
        .nth((u32::from(ch) - u32::from(first)) as usize)
}
