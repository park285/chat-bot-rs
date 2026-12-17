use std::collections::HashMap;

pub(super) fn link_destinations(input: &str) -> Vec<(usize, usize)> {
    let mut labels = paired_delimiters(input, b'[', b']');
    labels.sort_unstable();
    let parens: HashMap<usize, usize> = paired_delimiters(input, b'(', b')').into_iter().collect();
    let bytes = input.as_bytes();
    let mut destinations = Vec::new();
    let mut resume = 0;
    for (open, label_end) in labels {
        if open < resume || bytes.get(label_end + 1) != Some(&b'(') {
            continue;
        }
        if let Some(&close) = parens.get(&(label_end + 1)) {
            destinations.push((label_end + 2, close));
            resume = close + 1;
        }
    }
    destinations
}

fn paired_delimiters(input: &str, open: u8, close: u8) -> Vec<(usize, usize)> {
    let bytes = input.as_bytes();
    let mut pairs = Vec::new();
    let mut stack = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            byte if byte == open => stack.push(index),
            byte if byte == close => pairs.extend(stack.pop().map(|start| (start, index))),
            _ => {}
        }
        index += 1;
    }
    pairs
}
