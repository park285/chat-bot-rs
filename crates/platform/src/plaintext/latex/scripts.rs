use super::expression::Parser;
use super::symbols::{subscript, superscript};
use super::value::{MathValue, Parsed, Traits, Unsupported};

const LIMIT_SWITCHES: [(&str, bool); 3] = [
    ("\\limits", true),
    ("\\nolimits", false),
    ("\\displaylimits", true),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Script {
    Super,
    Sub,
}

impl Script {
    const fn from_marker(byte: u8) -> Option<Self> {
        match byte {
            b'^' => Some(Self::Super),
            b'_' => Some(Self::Sub),
            _ => None,
        }
    }

    const fn marker(self) -> char {
        match self {
            Self::Super => '^',
            Self::Sub => '_',
        }
    }

    fn glyph(self, ch: char) -> Option<char> {
        match self {
            Self::Super => superscript(ch),
            Self::Sub => subscript(ch),
        }
    }
}

pub(super) fn render_script(input: &str, script: Script) -> String {
    input
        .chars()
        .filter(|&ch| ch != ' ')
        .map(|ch| script.glyph(ch))
        .collect::<Option<String>>()
        .unwrap_or_else(|| format!("{}({input})", script.marker()))
}

#[derive(Default)]
struct Attached {
    superscript: Option<String>,
    subscript: Option<String>,
}

impl Attached {
    fn attach(&mut self, script: Script, text: String) -> Parsed<()> {
        let slot = match script {
            Script::Super => &mut self.superscript,
            Script::Sub => &mut self.subscript,
        };
        if slot.is_some() {
            return Err(Unsupported);
        }
        *slot = Some(text);
        Ok(())
    }

    fn limits(&self) -> Option<String> {
        let upper = self.superscript.as_deref().unwrap_or_default();
        let lower = self.subscript.as_deref().unwrap_or_default();
        (!upper.is_empty() || !lower.is_empty()).then(|| format!("[{upper}{lower}]"))
    }
}

impl Parser<'_> {
    pub(super) fn scripts(&mut self, value: MathValue, depth: usize) -> Parsed<MathValue> {
        let mut value = self.operator_limits(value);
        let mut attached = Attached::default();
        let mut grouped = false;
        while let Some(script) = self.script_marker() {
            let argument = self.argument(depth)?;
            if value.atoms == 0 {
                return Err(Unsupported);
            }
            let converted = converted_script(&argument, script);
            if !grouped {
                value = group_script_base(value);
                grouped = true;
            }
            if !value.is(Traits::LIMIT) {
                value.text.push_str(&converted);
            }
            attached.attach(script, converted)?;
        }
        if value.is(Traits::LIMIT)
            && let Some(limits) = attached.limits()
        {
            value.text.push_str(&limits);
        }
        Ok(value)
    }

    fn script_marker(&mut self) -> Option<Script> {
        let saved = self.pos;
        self.skip_spaces();
        let script = self.peek().and_then(Script::from_marker);
        self.pos = if script.is_some() {
            self.pos + 1
        } else {
            saved
        };
        script
    }

    fn operator_limits(&mut self, mut value: MathValue) -> MathValue {
        if !value.is(Traits::OPERATOR) {
            return value;
        }
        let saved = self.pos;
        self.skip_spaces();
        let rest = self.rest();
        for (name, limits) in LIMIT_SWITCHES {
            if rest.starts_with(name.as_bytes())
                && !rest.get(name.len()).is_some_and(u8::is_ascii_alphabetic)
            {
                self.pos += name.len();
                value.traits = value.traits.with(Traits::LIMIT, limits);
                return value;
            }
        }
        self.pos = saved;
        value
    }
}

fn converted_script(argument: &MathValue, script: Script) -> String {
    if argument.is(Traits::TEXT_MODE) && argument.text.contains([' ', '\t', '\n']) {
        format!("{}({})", script.marker(), argument.text)
    } else {
        render_script(&argument.text, script)
    }
}

fn group_script_base(mut value: MathValue) -> MathValue {
    if !value.is(Traits::LIMIT) && (value.is(Traits::COMPOUND) || value.atoms > 1) {
        value.text = format!("({})", value.text);
    }
    value
}
