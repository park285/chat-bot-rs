#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Counter,
    Gauge,
    Histogram,
}

impl Kind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Gauge => "gauge",
            Self::Histogram => "histogram",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Family {
    pub name: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

impl Family {
    pub const fn counter(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            help,
            kind: Kind::Counter,
        }
    }

    pub const fn gauge(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            help,
            kind: Kind::Gauge,
        }
    }

    pub const fn histogram(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            help,
            kind: Kind::Histogram,
        }
    }

    pub fn header(&self, out: &mut String) {
        header(out, self.name, self.help, self.kind);
    }
}

pub(super) fn header(out: &mut String, name: &str, help: &str, kind: Kind) {
    for part in [
        "# HELP ",
        name,
        " ",
        &workercontract::escape_help(help),
        "\n# TYPE ",
        name,
        " ",
        kind.as_str(),
        "\n",
    ] {
        out.push_str(part);
    }
}

pub(super) fn sample(out: &mut String, name: &str, labels: &str, value: &str) {
    out.push_str(name);
    if !labels.is_empty() {
        for part in ["{", labels, "}"] {
            out.push_str(part);
        }
    }
    for part in [" ", value, "\n"] {
        out.push_str(part);
    }
}

pub(super) fn labels(pairs: &[(&str, &str)]) -> String {
    let mut rendered = String::new();
    for (position, (name, value)) in pairs.iter().enumerate() {
        if position > 0 {
            rendered.push(',');
        }
        for part in [
            *name,
            "=\"",
            &workercontract::escape_label_value(value),
            "\"",
        ] {
            rendered.push_str(part);
        }
    }
    rendered
}

pub(super) fn with_le(labels: &str, bound: &str) -> String {
    let le = self::labels(&[("le", bound)]);
    if labels.is_empty() {
        le
    } else {
        [labels, ",", &le].concat()
    }
}

pub(super) fn counter(out: &mut String, family: &Family, value: u64) {
    family.header(out);
    sample(out, family.name, "", &value.to_string());
}

pub(super) fn gauge(out: &mut String, family: &Family, value: &str) {
    family.header(out);
    sample(out, family.name, "", value);
}
