use super::{Command, command_rest, prompt_or, split_word};

const GENERATION_REQUESTS: [&str; 7] = [
    "생성해줘",
    "생성해 줘",
    "생성",
    "만들어줘",
    "만들어 줘",
    "그려줘",
    "그려 줘",
];

pub(super) fn parse(rest: &str) -> Command<'_> {
    let prompt = rest.trim();
    if prompt.is_empty() {
        return Command::AskUsage;
    }
    if let Some(toggle) = thread_toggle(prompt) {
        return toggle;
    }
    let (word, tail) = split_word(prompt);
    match word {
        "페르소나" => prompt_or(tail, Command::PersonaSet, Command::PersonaStatus),
        "이미지" => image_intent(prompt, tail),
        "사진" => prompt_or(tail, Command::AskImage, Command::AskImageTip),
        "그림" | "그려줘" => prompt_or(tail, Command::DrawImage, Command::DrawImageTip),
        _ => Command::Ask(prompt),
    }
}

fn thread_toggle(prompt: &str) -> Option<Command<'static>> {
    match prompt {
        "쓰레드 켜기" | "스레드 켜기" | "인쓰레드 켜기" => {
            Some(Command::ThreadRepliesOn)
        }
        "쓰레드 끄기" | "스레드 끄기" | "인쓰레드 끄기" => {
            Some(Command::ThreadRepliesOff)
        }
        _ => None,
    }
}

fn image_intent<'a>(prompt: &'a str, tail: &'a str) -> Command<'a> {
    let media = tail.trim();
    if media.is_empty() {
        Command::AskImageTip
    } else if asks_about_generation_model(media) {
        Command::Ask(prompt)
    } else if let Some(request) = generation_request(media) {
        prompt_or(request, Command::DrawImage, Command::DrawImageTip)
    } else {
        Command::AskImage(media)
    }
}

fn generation_request(media: &str) -> Option<&str> {
    GENERATION_REQUESTS
        .iter()
        .find_map(|keyword| command_rest(media, keyword))
}

fn asks_about_generation_model(media: &str) -> bool {
    let mut words = media.split_whitespace();
    words.next() == Some("생성") && words.next().is_some_and(|word| word.starts_with("모델"))
}
