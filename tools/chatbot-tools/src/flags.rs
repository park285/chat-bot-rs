use std::fmt::Write as _;
use std::time::Duration;

#[cfg(test)]
mod tests;
use std::process::ExitCode;

pub struct Flag {
    pub name: &'static str,
    pub kind: &'static str,
    pub default: &'static str,
    pub usage: &'static str,
}

pub trait Options: Default {
    const NAME: &'static str;
    const FLAGS: &'static [Flag];

    fn set(&mut self, name: &str, value: &str) -> Result<(), String>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    Help(String),
    Usage(String),
}

pub type Parsed<O> = (O, Vec<String>);

pub fn parse<O: Options>(args: &[String]) -> Result<Parsed<O>, Exit> {
    let mut options = O::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--" {
            break;
        }
        let Some(flag) = arg.strip_prefix('-').filter(|flag| !flag.is_empty()) else {
            let mut positional = vec![arg.clone()];
            positional.extend(rest.cloned());
            return Ok((options, positional));
        };
        let flag = flag.trim_prefix('-');
        if flag.is_empty() || flag.starts_with(['-', '=']) {
            return Err(usage_error::<O>(&format!("invalid flag syntax: {arg}")));
        }
        let (name, inline) = flag
            .split_once('=')
            .map_or((flag, None), |(name, value)| (name, Some(value)));
        known::<O>(name)?;
        let value = match inline {
            Some(value) => value,
            None => rest
                .next()
                .ok_or_else(|| usage_error::<O>(&format!("missing value for flag --{name}")))?,
        };
        options.set(name, value).map_err(|reason| {
            usage_error::<O>(&format!("invalid value {value:?} for --{name}: {reason}"))
        })?;
    }
    Ok((options, rest.cloned().collect()))
}

fn known<O: Options>(name: &str) -> Result<(), Exit> {
    if O::FLAGS.iter().any(|flag| flag.name == name) {
        return Ok(());
    }
    if name == "help" || name == "h" {
        return Err(Exit::Help(usage::<O>()));
    }
    Err(usage_error::<O>(&format!("unknown flag: --{name}")))
}

fn usage_error<O: Options>(message: &str) -> Exit {
    Exit::Usage(format!("{message}\n{}", usage::<O>()))
}

pub fn usage<O: Options>() -> String {
    let mut flags: Vec<&Flag> = O::FLAGS.iter().collect();
    flags.sort_by_key(|flag| flag.name);
    flags
        .into_iter()
        .fold(format!("Usage: {}\n", O::NAME), |mut text, flag| {
            let default = if flag.default.is_empty() {
                String::new()
            } else {
                format!(" (default {})", flag.default)
            };
            let _ = writeln!(
                text,
                "  --{} <{}>  {}{default}",
                flag.name, flag.kind, flag.usage
            );
            text
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nanos(pub i64);

impl Nanos {
    pub fn positive(self) -> Option<Duration> {
        u64::try_from(self.0)
            .ok()
            .filter(|nanos| *nanos > 0)
            .map(Duration::from_nanos)
    }
}

pub fn duration(value: &str) -> Result<Nanos, String> {
    envutil::duration::parse(value)
        .map(Nanos)
        .ok_or_else(|| "parse error".to_owned())
}

pub fn int(value: &str) -> Result<i64, String> {
    value.parse().map_err(|_| "parse error".to_owned())
}

pub fn parse_flags<O: Options>(args: &[String]) -> Result<Parsed<O>, ExitCode> {
    parse(args).map_err(|exit| match exit {
        Exit::Help(text) => {
            eprint!("{text}");
            ExitCode::SUCCESS
        }
        Exit::Usage(text) => {
            eprint!("{text}");
            ExitCode::from(2)
        }
    })
}
