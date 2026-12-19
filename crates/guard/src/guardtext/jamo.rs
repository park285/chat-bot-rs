const SYLLABLE_BASE: u32 = 0xAC00;
const MEDIAL_COUNT: i64 = 21;
const FINAL_COUNT: i64 = 28;
const PLACEHOLDER: char = ' ';

const CONSONANTS: [char; 30] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ', 'ㄳ', 'ㄵ', 'ㄶ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ', 'ㅄ',
];
const INITIALS: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];
const MEDIALS: [char; 21] = [
    'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ', 'ㅞ',
    'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
];
const FINALS: [char; 28] = [
    '\0', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ', 'ㅀ',
    'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
];
const DOUBLED_INITIALS: [(char, char); 5] = [
    ('ㄱ', 'ㄲ'),
    ('ㄷ', 'ㄸ'),
    ('ㅂ', 'ㅃ'),
    ('ㅅ', 'ㅆ'),
    ('ㅈ', 'ㅉ'),
];
const MEDIAL_PAIRS: [(&str, char); 15] = [
    ("ㅏㅣ", 'ㅐ'),
    ("ㅑㅣ", 'ㅒ'),
    ("ㅐㅐ", 'ㅒ'),
    ("ㅓㅣ", 'ㅔ'),
    ("ㅕㅣ", 'ㅖ'),
    ("ㅔㅔ", 'ㅖ'),
    ("ㅗㅏ", 'ㅘ'),
    ("ㅗㅐ", 'ㅙ'),
    ("ㅗㅏㅣ", 'ㅙ'),
    ("ㅗㅣ", 'ㅚ'),
    ("ㅜㅓ", 'ㅝ'),
    ("ㅜㅔ", 'ㅞ'),
    ("ㅜㅓㅣ", 'ㅞ'),
    ("ㅜㅣ", 'ㅟ'),
    ("ㅡㅣ", 'ㅢ'),
];
const FINAL_PAIRS: [(&str, char); 13] = [
    ("ㄱㄱ", 'ㄲ'),
    ("ㄱㅅ", 'ㄳ'),
    ("ㄴㅈ", 'ㄵ'),
    ("ㄴㅎ", 'ㄶ'),
    ("ㄹㄱ", 'ㄺ'),
    ("ㄹㅁ", 'ㄻ'),
    ("ㄹㅂ", 'ㄼ'),
    ("ㄹㅅ", 'ㄽ'),
    ("ㄹㅌ", 'ㄾ'),
    ("ㄹㅍ", 'ㄿ'),
    ("ㄹㅎ", 'ㅀ'),
    ("ㅂㅅ", 'ㅄ'),
    ("ㅅㅅ", 'ㅆ'),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Consonant,
    Vowel,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Initial,
    Medial,
    Final,
}

fn kind(value: char) -> Kind {
    if CONSONANTS.contains(&value) {
        Kind::Consonant
    } else if MEDIALS.contains(&value) {
        Kind::Vowel
    } else {
        Kind::Other
    }
}

fn initial(group: &[char]) -> Option<char> {
    match group {
        [single] if INITIALS.contains(single) => Some(*single),
        [first, second] if first == second => DOUBLED_INITIALS
            .iter()
            .find(|(base, _)| base == first)
            .map(|&(_, doubled)| doubled),
        _ => None,
    }
}

fn pair_lookup(table: &[(&str, char)], group: &[char]) -> Option<char> {
    table
        .iter()
        .find(|(key, _)| key.chars().eq(group.iter().copied()))
        .map(|&(_, value)| value)
}

fn medial(group: &[char]) -> Option<char> {
    match group {
        [single] if MEDIALS.contains(single) => Some(*single),
        _ => pair_lookup(&MEDIAL_PAIRS, group),
    }
}

fn final_consonant(group: &[char]) -> Option<char> {
    match group {
        [single] if FINALS[1..].contains(single) => Some(*single),
        _ => pair_lookup(&FINAL_PAIRS, group),
    }
}

fn append_final_group(output: &mut Vec<char>, group: &[char]) -> Option<()> {
    match group {
        [_] => output.extend([PLACEHOLDER, initial(group)?]),
        [first, second] => match initial(group) {
            Some(doubled) => output.extend([PLACEHOLDER, doubled]),
            None => output.extend([*first, *second]),
        },
        [_, _, last] => match (final_consonant(&group[..2]), final_consonant(&group[1..])) {
            (Some(cluster), _) => output.extend([cluster, *last]),
            (None, Some(cluster)) => output.extend([group[0], cluster]),
            (None, None) => return None,
        },
        [_, _, _, _] => {
            output.extend([final_consonant(&group[..2])?, initial(&group[2..])?]);
        }
        _ => return None,
    }
    Some(())
}

struct Composer<'a> {
    input: &'a [char],
    output: Vec<char>,
    phase: Phase,
}

impl Composer<'_> {
    fn group_end(&self, start: usize) -> (usize, usize) {
        let group_kind = kind(self.input[start]);
        let mut end = start + 1;
        while end < self.input.len() && kind(self.input[end]) == group_kind {
            end += 1;
        }
        let resume = if end < self.input.len() {
            end - 1
        } else {
            start
        };
        (end, resume)
    }

    fn step(&mut self, start: usize) -> Option<usize> {
        let (end, resume) = self.group_end(start);
        let group = &self.input[start..end];
        let last = self.input.len() == resume + 1;
        match self.phase {
            Phase::Initial => {
                self.output.push(initial(group)?);
                self.phase = Phase::Medial;
            }
            Phase::Medial => {
                self.output.push(medial(group)?);
                if last {
                    self.output.push(PLACEHOLDER);
                }
                self.phase = Phase::Final;
            }
            Phase::Final if last => self.output.push(final_consonant(group)?),
            Phase::Final => {
                append_final_group(&mut self.output, group)?;
                self.phase = Phase::Medial;
            }
        }
        Some(resume + 1)
    }
}

fn index_of(table: &[char], value: char) -> i64 {
    if value == PLACEHOLDER {
        return 0;
    }
    table
        .iter()
        .position(|&entry| entry == value)
        .and_then(|index| i64::try_from(index).ok())
        .unwrap_or(-1)
}

fn combine(jamos: &[char]) -> Option<String> {
    if !jamos.len().is_multiple_of(3) {
        return None;
    }
    let base = i64::from(SYLLABLE_BASE);
    let (syllables, _) = jamos.as_chunks::<3>();
    Some(
        syllables
            .iter()
            .map(|&[initial, medial, last]| {
                let code = base
                    + index_of(&INITIALS, initial) * MEDIAL_COUNT * FINAL_COUNT
                    + index_of(&MEDIALS, medial) * FINAL_COUNT
                    + index_of(&FINALS, last);
                u32::try_from(code)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
            })
            .collect(),
    )
}

pub(super) fn compose(jamos: &[char]) -> Option<String> {
    let mut composer = Composer {
        input: jamos,
        output: Vec::with_capacity(jamos.len() + 2),
        phase: Phase::Initial,
    };
    let mut position = 0;
    while position < jamos.len() {
        position = composer.step(position)?;
    }
    combine(&composer.output).filter(|composed| !composed.is_empty())
}
