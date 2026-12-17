use crate::emoticon::PACK_PACKCON;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmoticonCommand<'a> {
    pub pack: &'static str,
    rest: &'a str,
}

impl<'a> EmoticonCommand<'a> {
    pub const fn packcon(rest: &'a str) -> Self {
        Self {
            pack: PACK_PACKCON,
            rest,
        }
    }

    pub fn query(&self) -> &'a str {
        self.rest.split_whitespace().next().unwrap_or_default()
    }

    pub fn sub_arg(&self) -> String {
        self.rest
            .split_whitespace()
            .skip(1)
            .collect::<Vec<_>>()
            .join(" ")
    }
}
