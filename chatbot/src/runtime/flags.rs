use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Switch,
    Text,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Spec {
    pub name: &'static str,
    pub kind: Kind,
    pub usage: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token<'a> {
    Operand,
    Terminator,
    Flag {
        name: &'a str,
        inline: Option<&'a str>,
    },
}

impl<'a> Token<'a> {
    fn classify(arg: &'a str) -> Result<Self, Rejection> {
        let Some(flag) = arg.strip_prefix('-').filter(|rest| !rest.is_empty()) else {
            return Ok(Self::Operand);
        };
        let name = match flag.strip_prefix('-') {
            Some("") => return Ok(Self::Terminator),
            Some(double) => double,
            None => flag,
        };
        if name.starts_with(['-', '=']) {
            return Err(Rejection::Invalid(format!("invalid flag syntax: {arg}")));
        }
        Ok(match name.split_once('=') {
            Some((name, value)) => Self::Flag {
                name,
                inline: Some(value),
            },
            None => Self::Flag { name, inline: None },
        })
    }
}

impl Spec {
    fn value(
        &self,
        inline: Option<&str>,
        remaining: &mut std::slice::Iter<'_, String>,
    ) -> Result<String, Rejection> {
        let name = self.name;
        match (self.kind, inline) {
            (Kind::Switch, None) => Ok("true".to_owned()),
            (Kind::Switch, Some(raw)) => switch_value(raw).ok_or_else(|| {
                Rejection::Invalid(format!("invalid boolean value {raw:?} for --{name}"))
            }),
            (Kind::Text, Some(value)) => Ok(value.to_owned()),
            (Kind::Text, None) => remaining
                .next()
                .cloned()
                .ok_or_else(|| Rejection::Invalid(format!("missing value for flag --{name}"))),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Rejection {
    Help,
    Invalid(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Parsed {
    pub values: BTreeMap<&'static str, String>,
    pub rest: Vec<String>,
}

impl Parsed {
    pub(super) fn switch(&self, name: &str) -> bool {
        self.values.get(name).is_some_and(|value| value == "true")
    }

    pub(super) fn text(&self, name: &str) -> &str {
        self.values.get(name).map_or("", String::as_str)
    }
}

pub(super) struct FlagSet<'a> {
    pub name: &'a str,
    pub specs: &'static [Spec],
}

impl FlagSet<'_> {
    pub(super) fn parse(&self, args: &[String]) -> Result<Parsed, Rejection> {
        let mut parsed = Parsed::default();
        let mut remaining = args.iter();
        while let Some(arg) = remaining.as_slice().first() {
            let token = Token::classify(arg)?;
            if token != Token::Operand {
                remaining.next();
            }
            let Token::Flag { name, inline } = token else {
                break;
            };
            let spec = self.spec(name)?;
            let value = spec.value(inline, &mut remaining)?;
            parsed.values.insert(spec.name, value);
        }
        parsed.rest = remaining.cloned().collect();
        Ok(parsed)
    }

    fn spec(&self, name: &str) -> Result<&'static Spec, Rejection> {
        self.specs
            .iter()
            .find(|spec| spec.name == name)
            .ok_or_else(|| {
                if matches!(name, "h" | "help") {
                    Rejection::Help
                } else {
                    Rejection::Invalid(format!("unknown flag: --{name}"))
                }
            })
    }

    pub(super) fn usage(&self) -> String {
        let mut text = if self.name.is_empty() {
            "Usage:\n".to_owned()
        } else {
            format!("Usage: {}\n", self.name)
        };
        let mut specs: Vec<&Spec> = self.specs.iter().collect();
        specs.sort_by_key(|spec| spec.name);
        for spec in specs {
            let suffix = if spec.kind == Kind::Text {
                " <string>"
            } else {
                ""
            };
            let _ = writeln!(text, "  --{}{suffix}  {}", spec.name, spec.usage);
        }
        text
    }

    pub(super) fn report(&self, rejection: &Rejection) -> String {
        match rejection {
            Rejection::Help => self.usage(),
            Rejection::Invalid(message) => format!("{message}\n{}", self.usage()),
        }
    }
}

fn switch_value(raw: &str) -> Option<String> {
    match raw {
        "true" => Some("true".to_owned()),
        "false" => Some("false".to_owned()),
        _ => None,
    }
}
