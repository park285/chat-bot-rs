use std::ops::Range;

use regex_syntax::ast::{
    self, AssertionKind, Ast, ClassPerlKind, ClassSet, ClassSetItem, ClassUnicodeKind, Flag,
    FlagsItemKind, GroupKind, HexLiteralKind, LiteralKind, RepetitionKind, RepetitionRange,
    SpecialLiteralKind,
};

use super::class::{CharSet, class_set};
use super::names;
use super::node::{Flags, Node, Op};
use super::stack::{Parser, Repeat};
use super::{NEST_LIMIT, PatternError};

const MAX_REPEAT: u32 = 1000;
const MAX_HEIGHT: usize = 1000;

pub struct Parsed {
    pub root: Node,
    pub canonical: String,
}

struct Edit {
    range: Range<usize>,
    text: String,
}

struct Walker<'p> {
    pattern: &'p str,
    parser: Parser,
    edits: Vec<Edit>,
    captures: u32,
}

pub fn parse(pattern: &str) -> Result<Parsed, PatternError> {
    let escaped = escape_literal_braces(pattern);
    let pattern = escaped.as_str();
    let ast = ast::parse::ParserBuilder::new()
        .octal(true)
        .nest_limit(NEST_LIMIT)
        .build()
        .parse(pattern)
        .map_err(|error| PatternError::Syntax(error.kind().to_string()))?;
    let mut walker = Walker {
        pattern,
        parser: Parser::new(),
        edits: Vec::new(),
        captures: 0,
    };
    walker.visit(&ast)?;
    let root = walker.parser.finish()?;
    if root.height() > MAX_HEIGHT {
        return Err(PatternError::Syntax(
            "expression nests too deeply".to_owned(),
        ));
    }
    let canonical = apply_edits(pattern, 0, &walker.edits);
    Ok(Parsed { root, canonical })
}

fn apply_edits(text: &str, offset: usize, edits: &[Edit]) -> String {
    let mut output = String::with_capacity(text.len() + edits.len() * 16);
    let mut position = 0;
    for edit in edits {
        let start = edit.range.start - offset;
        output.push_str(&text[position..start]);
        output.push_str(&edit.text);
        position = edit.range.end - offset;
    }
    output.push_str(&text[position..]);
    output
}

fn unsupported(construct: &str) -> PatternError {
    PatternError::Unsupported(construct.to_owned())
}

const fn span_range(span: &ast::Span) -> Range<usize> {
    span.start.offset..span.end.offset
}

impl Walker<'_> {
    fn visit(&mut self, ast: &Ast) -> Result<(), PatternError> {
        match ast {
            Ast::Empty(_) => Ok(()),
            Ast::Flags(set) => self.set_flags(&set.flags),
            Ast::Literal(literal) => self.literal(literal),
            Ast::Dot(_) => {
                let any = self.parser.flags.contains(Flags::DOT_NL);
                self.parser
                    .op(if any { Op::AnyChar } else { Op::AnyCharNotNl });
                Ok(())
            }
            Ast::Assertion(assertion) => self.assertion(assertion),
            Ast::ClassUnicode(class) => self.standalone_unicode(class),
            Ast::ClassPerl(class) => self.standalone_perl(class),
            Ast::ClassBracketed(class) => self.bracketed(class),
            Ast::Repetition(repetition) => self.repetition(repetition),
            Ast::Group(group) => self.group(group),
            Ast::Alternation(alternation) => self.alternation(&alternation.asts),
            Ast::Concat(concat) => concat.asts.iter().try_for_each(|ast| self.visit(ast)),
        }
    }

    fn set_flags(&mut self, flags: &ast::Flags) -> Result<(), PatternError> {
        let mut enabled = true;
        let mut current = self.parser.flags;
        for item in &flags.items {
            match &item.kind {
                FlagsItemKind::Negation => enabled = false,
                FlagsItemKind::Flag(flag) => current = apply_flag(current, *flag, enabled)?,
            }
        }
        self.parser.flags = current;
        Ok(())
    }

    fn literal(&mut self, literal: &ast::Literal) -> Result<(), PatternError> {
        self.check_literal(literal)?;
        self.parser.literal(literal.c);
        Ok(())
    }

    fn check_literal(&self, literal: &ast::Literal) -> Result<(), PatternError> {
        match literal.kind {
            LiteralKind::Octal => {
                let text = &self.pattern[span_range(&literal.span)];
                let backreference = text.len() == 2 && !text.ends_with('0');
                if backreference {
                    return Err(PatternError::Syntax(format!(
                        "invalid escape sequence: {text}"
                    )));
                }
                Ok(())
            }
            LiteralKind::HexFixed(HexLiteralKind::X) | LiteralKind::HexBrace(HexLiteralKind::X) => {
                Ok(())
            }
            LiteralKind::HexFixed(_) | LiteralKind::HexBrace(_) => {
                Err(unsupported("a \\u or \\U escape"))
            }
            LiteralKind::Special(SpecialLiteralKind::Space) => Err(unsupported("an escaped space")),
            _ => Ok(()),
        }
    }

    fn assertion(&mut self, assertion: &ast::Assertion) -> Result<(), PatternError> {
        let one_line = self.parser.flags.contains(Flags::ONE_LINE);
        match assertion.kind {
            AssertionKind::StartLine if one_line => self.parser.op(Op::BeginText),
            AssertionKind::StartLine => self.parser.op(Op::BeginLine),
            AssertionKind::EndLine if one_line => {
                let flags = self.parser.flags.with(Flags::WAS_DOLLAR);
                self.parser.push(Node::new(Op::EndText, flags));
            }
            AssertionKind::EndLine => self.parser.op(Op::EndLine),
            AssertionKind::StartText => self.parser.op(Op::BeginText),
            AssertionKind::EndText => self.parser.op(Op::EndText),
            AssertionKind::WordBoundary => self.boundary(assertion, Op::WordBoundary, "(?-u:\\b)"),
            AssertionKind::NotWordBoundary => {
                self.boundary(assertion, Op::NoWordBoundary, "(?-u:\\B)");
            }
            AssertionKind::WordBoundaryStartAngle => self.angle(assertion, '<'),
            AssertionKind::WordBoundaryEndAngle => self.angle(assertion, '>'),
            _ => return Err(unsupported("a Unicode word boundary assertion")),
        }
        Ok(())
    }

    fn boundary(&mut self, assertion: &ast::Assertion, op: Op, canonical: &str) {
        self.edits.push(Edit {
            range: span_range(&assertion.span),
            text: canonical.to_owned(),
        });
        self.parser.op(op);
    }

    fn angle(&mut self, assertion: &ast::Assertion, letter: char) {
        self.edits.push(Edit {
            range: span_range(&assertion.span),
            text: letter.to_string(),
        });
        self.parser.literal(letter);
    }

    fn standalone_unicode(&mut self, class: &ast::ClassUnicode) -> Result<(), PatternError> {
        let set = self.unicode_set(class)?;
        self.push_class(span_range(&class.span), set);
        Ok(())
    }

    fn standalone_perl(&mut self, class: &ast::ClassPerl) -> Result<(), PatternError> {
        let set = self.perl_set(class)?;
        self.push_class(span_range(&class.span), set);
        Ok(())
    }

    fn push_class(&mut self, range: Range<usize>, set: CharSet) {
        self.edits.push(Edit {
            range,
            text: set.render(),
        });
        self.parser.push_class(set);
    }

    fn bracketed(&mut self, class: &ast::ClassBracketed) -> Result<(), PatternError> {
        let items = match &class.kind {
            ClassSet::BinaryOp(_) => return Err(unsupported("a class set operation (&&, --, ~~)")),
            ClassSet::Item(item) => self.item_set(item)?,
        };
        let set = if class.negated {
            items.negated()
        } else {
            items
        };
        self.push_class(span_range(&class.span), set);
        Ok(())
    }

    fn group_set(&self, base: &CharSet, negated: bool) -> CharSet {
        let folded = if self.parser.flags.fold() {
            base.folded()
        } else {
            base.clone()
        };
        if negated { folded.negated() } else { folded }
    }

    fn unicode_set(&self, class: &ast::ClassUnicode) -> Result<CharSet, PatternError> {
        let (text, negated) = unicode_text(class)?;
        Ok(self.group_set(&class_set(&text)?, negated))
    }

    fn perl_set(&self, class: &ast::ClassPerl) -> Result<CharSet, PatternError> {
        let base = class_set(&format!("[{}]", perl_items(&class.kind)))?;
        Ok(self.group_set(&base, class.negated))
    }

    fn item_set(&self, item: &ClassSetItem) -> Result<CharSet, PatternError> {
        match item {
            ClassSetItem::Empty(_) => Ok(CharSet::empty()),
            ClassSetItem::Ascii(ascii) => {
                let text = self.pattern[span_range(&ascii.span)].replacen("[:^", "[:", 1);
                Ok(self.group_set(&class_set(&format!("[{text}]"))?, ascii.negated))
            }
            ClassSetItem::Literal(literal) => {
                self.check_literal(literal)?;
                let code_point = u32::from(literal.c);
                Ok(self.group_set(&CharSet::from_ranges(vec![(code_point, code_point)]), false))
            }
            ClassSetItem::Range(range) => {
                self.check_literal(&range.start)?;
                self.check_literal(&range.end)?;
                let bounds = (u32::from(range.start.c), u32::from(range.end.c));
                Ok(self.group_set(&CharSet::from_ranges(vec![bounds]), false))
            }
            ClassSetItem::Unicode(class) => self.unicode_set(class),
            ClassSetItem::Perl(class) => self.perl_set(class),
            ClassSetItem::Bracketed(_) => Err(unsupported("a nested bracket class")),
            ClassSetItem::Union(union) => {
                union.items.iter().try_fold(CharSet::empty(), |set, item| {
                    Ok(set.union(&self.item_set(item)?))
                })
            }
        }
    }

    fn repetition(&mut self, repetition: &ast::Repetition) -> Result<(), PatternError> {
        if matches!(*repetition.ast, Ast::Repetition(_)) {
            return Err(PatternError::Syntax(
                "invalid nested repetition operator".to_owned(),
            ));
        }
        self.visit(&repetition.ast)?;
        let (op, min, max) = repetition_bounds(&repetition.op.kind)?;
        let flags = self.parser.flags.toggled(if repetition.greedy {
            Flags::default()
        } else {
            Flags::NON_GREEDY
        });
        self.parser.repeat(&Repeat {
            op,
            min,
            max,
            flags,
        })
    }

    fn group(&mut self, group: &ast::Group) -> Result<(), PatternError> {
        match &group.kind {
            GroupKind::CaptureIndex(_) => self.open_capture(),
            GroupKind::CaptureName { name, .. } => {
                let valid = name
                    .name
                    .chars()
                    .all(|letter| letter == '_' || letter.is_ascii_alphanumeric());
                if !valid {
                    return Err(PatternError::Syntax(format!(
                        "invalid named capture: {}",
                        name.name
                    )));
                }
                self.open_capture();
            }
            GroupKind::NonCapturing(flags) => {
                self.parser.open(0);
                self.set_flags(flags)?;
            }
        }
        self.visit(&group.ast)?;
        self.parser.close()
    }

    fn open_capture(&mut self) {
        self.captures += 1;
        self.parser.open(self.captures);
    }

    fn alternation(&mut self, branches: &[Ast]) -> Result<(), PatternError> {
        for (index, branch) in branches.iter().enumerate() {
            self.visit(branch)?;
            if index + 1 < branches.len() {
                self.parser.vertical_bar();
            }
        }
        Ok(())
    }
}

fn apply_flag(flags: Flags, flag: Flag, enabled: bool) -> Result<Flags, PatternError> {
    Ok(match flag {
        Flag::CaseInsensitive => flags.set(Flags::FOLD_CASE, enabled),
        Flag::MultiLine => flags.set(Flags::ONE_LINE, !enabled),
        Flag::DotMatchesNewLine => flags.set(Flags::DOT_NL, enabled),
        Flag::SwapGreed => flags.set(Flags::NON_GREEDY, enabled),
        Flag::Unicode | Flag::CRLF | Flag::IgnoreWhitespace => {
            return Err(unsupported("the u, R or x flag"));
        }
    })
}

type Bounds = (Op, u32, Option<u32>);

fn repetition_bounds(kind: &RepetitionKind) -> Result<Bounds, PatternError> {
    let bounds = match kind {
        RepetitionKind::ZeroOrOne => (Op::Quest, 0, None),
        RepetitionKind::ZeroOrMore => (Op::Star, 0, None),
        RepetitionKind::OneOrMore => (Op::Plus, 0, None),
        RepetitionKind::Range(RepetitionRange::Exactly(count)) => {
            (Op::Repeat, *count, Some(*count))
        }
        RepetitionKind::Range(RepetitionRange::AtLeast(min)) => (Op::Repeat, *min, None),
        RepetitionKind::Range(RepetitionRange::Bounded(min, max)) => (Op::Repeat, *min, Some(*max)),
    };
    if bounds.1 > MAX_REPEAT || bounds.2.is_some_and(|max| max > MAX_REPEAT) {
        return Err(PatternError::Syntax("invalid repeat count".to_owned()));
    }
    Ok(bounds)
}

const fn perl_items(kind: &ClassPerlKind) -> &'static str {
    match kind {
        ClassPerlKind::Digit => "0-9",
        ClassPerlKind::Space => "\\t\\n\\x0C\\r ",
        ClassPerlKind::Word => "0-9A-Za-z_",
    }
}

fn unicode_text(class: &ast::ClassUnicode) -> Result<(String, bool), PatternError> {
    let (name, inverted) = match &class.kind {
        ClassUnicodeKind::OneLetter(letter) => (letter.to_string(), false),
        ClassUnicodeKind::Named(name) => name
            .strip_prefix('^')
            .map_or_else(|| (name.clone(), false), |name| (name.to_owned(), true)),
        ClassUnicodeKind::NamedValue { .. } => {
            return Err(PatternError::Syntax(
                "invalid character class range".to_owned(),
            ));
        }
    };
    let (body, table_inverted) = names::resolve(&name)
        .ok_or_else(|| PatternError::Syntax(format!("invalid character class range: {name}")))?;
    let negated = class.negated ^ inverted ^ table_inverted;
    if body == SURROGATE_CATEGORY {
        return Ok(("[^\\x{0}-\\x{10FFFF}]".to_owned(), negated));
    }
    Ok((format!("\\p{{{body}}}"), negated))
}

const SURROGATE_CATEGORY: &str = "gc=Cs";

fn escape_literal_braces(pattern: &str) -> String {
    let bytes = pattern.as_bytes();
    let mut output = String::with_capacity(pattern.len() + 4);
    let mut position = 0;
    let mut copied = 0;
    while position < bytes.len() {
        let next = match bytes[position] {
            b'\\' => escape_end(bytes, position),
            b'[' => class_end(bytes, position),
            b'{' if !is_repeat_operator(&bytes[position..]) => {
                output.push_str(&pattern[copied..position]);
                output.push('\\');
                copied = position;
                position + 1
            }
            _ => position + 1,
        };
        position = next;
    }
    output.push_str(&pattern[copied..]);
    output
}

fn escape_end(bytes: &[u8], start: usize) -> usize {
    let braced = matches!(bytes.get(start + 1), Some(b'p' | b'P' | b'x'))
        && bytes.get(start + 2) == Some(&b'{');
    if !braced {
        return start + 2;
    }
    bytes[start..]
        .iter()
        .position(|&byte| byte == b'}')
        .map_or(bytes.len(), |index| start + index + 1)
}

fn class_end(bytes: &[u8], start: usize) -> usize {
    let mut position = start + 1;
    if bytes.get(position) == Some(&b'^') {
        position += 1;
    }
    let mut first = true;
    while position < bytes.len() && (first || bytes[position] != b']') {
        first = false;
        position = match (bytes[position], bytes.get(position + 1)) {
            (b'\\', _) => escape_end(bytes, position),
            (b'[', Some(b':')) => position + posix_class_len(&bytes[position..]),
            _ => position + 1,
        };
    }
    position + 1
}

fn posix_class_len(bytes: &[u8]) -> usize {
    bytes
        .windows(2)
        .skip(2)
        .position(|pair| pair == b":]")
        .map_or(1, |index| index + 4)
}

fn repeat_count_len(bytes: &[u8]) -> Option<usize> {
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let leading_zero = digits >= 2 && bytes[0] == b'0';
    (digits > 0 && !leading_zero).then_some(digits)
}

fn is_repeat_operator(bytes: &[u8]) -> bool {
    let rest = &bytes[1..];
    let Some(min) = repeat_count_len(rest) else {
        return false;
    };
    let rest = &rest[min..];
    let rest = match rest.split_first() {
        Some((b',', after)) if after.first() == Some(&b'}') => after,
        Some((b',', after)) => match repeat_count_len(after) {
            Some(max) => &after[max..],
            None => return false,
        },
        _ => rest,
    };
    rest.first() == Some(&b'}')
}
