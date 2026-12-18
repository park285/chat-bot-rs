use super::PatternError;
use super::class::{CharSet, min_fold};
use super::factor::factor;
use super::node::{Flags, Node, Op};

const MAX_REPEAT_PRODUCT: u32 = 1000;

pub struct Parser {
    pub flags: Flags,
    stack: Vec<Node>,
}

pub struct Repeat {
    pub op: Op,
    pub min: u32,
    pub max: Option<u32>,
    pub flags: Flags,
}

impl Parser {
    pub const fn new() -> Self {
        Self {
            flags: Flags::ONE_LINE,
            stack: Vec::new(),
        }
    }

    pub fn op(&mut self, op: Op) {
        self.push(Node::new(op, self.flags));
    }

    pub fn literal(&mut self, letter: char) {
        let code_point = if self.flags.fold() {
            min_fold(letter)
        } else {
            letter
        };
        self.push(Node::literal(vec![code_point], self.flags));
    }

    pub fn push_class(&mut self, set: CharSet) {
        self.push(Node::class(set, self.flags));
    }

    pub fn open(&mut self, cap: u32) {
        let mut paren = Node::new(Op::LeftParen, self.flags);
        paren.cap = cap;
        self.push(paren);
    }

    pub fn vertical_bar(&mut self) {
        self.concat();
        if !self.swap_vertical_bar() {
            self.op(Op::VerticalBar);
        }
    }

    fn close_alternation(&mut self) {
        self.concat();
        if self.swap_vertical_bar() {
            self.stack.pop();
        }
        self.alternate();
    }

    pub fn close(&mut self) -> Result<(), PatternError> {
        self.close_alternation();
        let unexpected = || PatternError::Syntax("unexpected )".to_owned());
        let inner = self.stack.pop().ok_or_else(unexpected)?;
        let paren = self
            .stack
            .pop()
            .filter(|paren| paren.op == Op::LeftParen)
            .ok_or_else(unexpected)?;
        self.flags = paren.flags;
        if paren.cap == 0 {
            self.push(inner);
        } else {
            let mut capture = Node::with_subs(Op::Capture, vec![inner]);
            capture.flags = paren.flags;
            capture.cap = paren.cap;
            self.push(capture);
        }
        Ok(())
    }

    pub fn repeat(&mut self, repeat: &Repeat) -> Result<(), PatternError> {
        let sub = self
            .stack
            .pop_if(|top| !top.op.is_pseudo())
            .ok_or_else(|| {
                PatternError::Syntax("missing argument to repetition operator".to_owned())
            })?;
        let mut node = Node::with_subs(repeat.op, vec![sub]);
        node.flags = repeat.flags;
        node.min = repeat.min;
        node.max = repeat.max;
        let large = repeat.min >= 2 || repeat.max.is_some_and(|max| max >= 2);
        if repeat.op == Op::Repeat && large && !repeat_is_valid(&node, MAX_REPEAT_PRODUCT) {
            return Err(PatternError::Syntax("invalid repeat count".to_owned()));
        }
        self.stack.push(node);
        Ok(())
    }

    pub fn finish(mut self) -> Result<Node, PatternError> {
        self.close_alternation();
        match (self.stack.pop(), self.stack.is_empty()) {
            (Some(root), true) => Ok(root),
            _ => Err(PatternError::Syntax("missing closing )".to_owned())),
        }
    }

    pub fn push(&mut self, node: Node) {
        let literal = self.class_literal(&node);
        if self.maybe_concat(literal) {
            return;
        }
        let node = literal.map_or(node, |(code_point, flags)| {
            Node::literal(vec![code_point], flags)
        });
        self.stack.push(node);
    }

    fn class_literal(&self, node: &Node) -> Option<(char, Flags)> {
        if node.op != Op::CharClass {
            return None;
        }
        let (code_point, flags) = match node.class.single_char() {
            Some(code_point) => (code_point, self.flags.without(Flags::FOLD_CASE)),
            None => (node.class.fold_pair()?, self.flags.with(Flags::FOLD_CASE)),
        };
        char::from_u32(code_point).map(|code_point| (code_point, flags))
    }

    fn maybe_concat(&mut self, replacement: Option<(char, Flags)>) -> bool {
        let count = self.stack.len();
        if count < 2 {
            return false;
        }
        let (below, top) = self.stack.split_at_mut(count - 1);
        let (re2, re1) = (&mut below[count - 2], &mut top[0]);
        if re1.op != Op::Literal || re2.op != Op::Literal || re1.fold() != re2.fold() {
            return false;
        }
        re2.chars.extend_from_slice(&re1.chars);
        if let Some((code_point, flags)) = replacement {
            *re1 = Node::literal(vec![code_point], flags);
            return true;
        }
        self.stack.pop();
        false
    }

    fn take_above_pseudo(&mut self) -> Vec<Node> {
        let start = self
            .stack
            .iter()
            .rposition(|node| node.op.is_pseudo())
            .map_or(0, |index| index + 1);
        self.stack.split_off(start)
    }

    pub fn concat(&mut self) {
        self.maybe_concat(None);
        let subs = self.take_above_pseudo();
        if subs.is_empty() {
            self.push(Node::new(Op::EmptyMatch, Flags::default()));
            return;
        }
        self.push(collapse(subs, Op::Concat));
    }

    pub fn alternate(&mut self) {
        let mut subs = self.take_above_pseudo();
        if let Some(last) = subs.last_mut() {
            clean_alt(last);
        }
        if subs.is_empty() {
            self.push(Node::new(Op::NoMatch, Flags::default()));
            return;
        }
        self.push(collapse(subs, Op::Alternate));
    }

    fn merge_top_classes(&mut self, count: usize) {
        let Some(mut re1) = self.stack.pop() else {
            return;
        };
        let re3 = &mut self.stack[count - 3];
        if re1.op > re3.op {
            std::mem::swap(&mut re1, re3);
        }
        merge_char_class(re3, &re1);
    }

    pub fn swap_vertical_bar(&mut self) -> bool {
        let count = self.stack.len();
        let bar_below = count >= 2 && self.stack[count - 2].op == Op::VerticalBar;
        if !bar_below {
            return false;
        }
        let mergeable = count >= 3
            && self.stack[count - 1].is_char_class()
            && self.stack[count - 3].is_char_class();
        if mergeable {
            self.merge_top_classes(count);
            return true;
        }
        if count >= 3 {
            clean_alt(&mut self.stack[count - 3]);
        }
        self.stack.swap(count - 2, count - 1);
        true
    }
}

pub fn collapse(subs: Vec<Node>, op: Op) -> Node {
    let mut subs = subs;
    if subs.len() == 1 {
        return subs.remove(0);
    }
    let mut flat = Vec::with_capacity(subs.len());
    for sub in subs {
        if sub.op == op {
            flat.extend(sub.subs);
        } else {
            flat.push(sub);
        }
    }
    if op == Op::Alternate {
        flat = factor(flat);
        if flat.len() == 1 {
            return flat.remove(0);
        }
    }
    Node::with_subs(op, flat)
}

pub fn clean_alt(node: &mut Node) {
    if node.op != Op::CharClass {
        return;
    }
    if node.class.is_full() {
        node.op = Op::AnyChar;
        node.class = CharSet::empty();
    } else if node.class.is_all_but_newline() {
        node.op = Op::AnyCharNotNl;
        node.class = CharSet::empty();
    }
}

fn literal_set(node: &Node) -> CharSet {
    let set = CharSet::from_ranges(
        node.chars
            .iter()
            .map(|&code_point| (u32::from(code_point), u32::from(code_point)))
            .collect(),
    );
    if node.fold() { set.folded() } else { set }
}

fn matches_newline(node: &Node) -> bool {
    match node.op {
        Op::Literal => node.chars == ['\n'],
        Op::CharClass => node.class.contains(u32::from('\n')),
        Op::AnyChar => true,
        _ => false,
    }
}

pub fn merge_char_class(dst: &mut Node, src: &Node) {
    match dst.op {
        Op::AnyCharNotNl if matches_newline(src) => dst.op = Op::AnyChar,
        Op::CharClass => {
            let addition = if src.op == Op::Literal {
                literal_set(src)
            } else {
                src.class.clone()
            };
            dst.class = dst.class.union(&addition);
        }
        Op::Literal => {
            let same = src.chars.first() == dst.chars.first() && src.fold() == dst.fold();
            if !same {
                dst.class = literal_set(dst).union(&literal_set(src));
                dst.op = Op::CharClass;
                dst.chars.clear();
            }
        }
        _ => {}
    }
}

fn repeat_is_valid(node: &Node, mut budget: u32) -> bool {
    if node.op == Op::Repeat {
        let limit = match node.max {
            Some(0) => return true,
            Some(max) => max,
            None => node.min,
        };
        if limit > budget {
            return false;
        }
        budget = budget.checked_div(limit).unwrap_or(budget);
    }
    node.subs.iter().all(|sub| repeat_is_valid(sub, budget))
}
