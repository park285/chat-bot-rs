mod admin;
mod commands;
mod partition;
mod question;

use super::Command;

type Case = (&'static str, Option<Command<'static>>);

fn assert_cases(cases: &[Case]) {
    for (input, want) in cases {
        assert_eq!(Command::parse(input).as_ref(), want.as_ref(), "{input:?}");
    }
}
