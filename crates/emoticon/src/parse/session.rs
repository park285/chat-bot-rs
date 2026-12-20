use super::{Command, split_word};

pub(super) fn parse(rest: &str) -> Option<Command<'_>> {
    let args = rest.trim_start();
    if args.is_empty() {
        return Some(Command::SessionList);
    }
    let (word, tail) = split_word(args);
    match word {
        "삭제" => Some(Command::SessionDelete(tail.trim())),
        "핀해제" => Some(Command::SessionUnpin(tail.trim())),
        "핀" => Some(Command::SessionPin(tail.trim())),
        "새로" => tail.trim().is_empty().then_some(Command::SessionNew),
        _ => {
            let number = args.trim_end();
            number
                .bytes()
                .all(|byte| byte.is_ascii_digit())
                .then_some(Command::SessionLoad(number))
        }
    }
}
