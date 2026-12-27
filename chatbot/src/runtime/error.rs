use std::borrow::Cow;
use std::error::Error;
use std::fmt;

use chatbot_platform::errorchain::Chain;

pub(super) type BoxError = Box<dyn Error + Send + Sync>;

#[derive(Debug)]
pub(super) enum StageError {
    Leaf(Cow<'static, str>),
    Transparent(BoxError),
    Wrap {
        stage: Cow<'static, str>,
        source: BoxError,
    },
    WithNote {
        failure: Box<Self>,
        notes: Vec<BoxError>,
    },
}

impl StageError {
    pub(super) fn leaf(message: impl Into<Cow<'static, str>>) -> Self {
        Self::Leaf(message.into())
    }

    pub(super) fn transparent<E: Error + Send + Sync + 'static>(source: E) -> Self {
        Self::Transparent(Box::new(source))
    }

    pub(super) fn wrap<E: Error + Send + Sync + 'static>(
        stage: impl Into<Cow<'static, str>>,
        source: E,
    ) -> Self {
        Self::Wrap {
            stage: stage.into(),
            source: Box::new(source),
        }
    }

    pub(super) fn wrap_boxed(stage: impl Into<Cow<'static, str>>, source: BoxError) -> Self {
        Self::Wrap {
            stage: stage.into(),
            source,
        }
    }

    pub(super) fn with_note(mut self, note: BoxError) -> Self {
        if let Self::WithNote { notes, .. } = &mut self {
            notes.push(note);
            self
        } else {
            Self::WithNote {
                failure: Box::new(self),
                notes: vec![note],
            }
        }
    }
}

pub(super) fn fmt_notes(
    failure: &StageError,
    notes: &[BoxError],
    formatter: &mut fmt::Formatter<'_>,
    chain: fn(&(dyn Error + 'static), &mut fmt::Formatter<'_>) -> fmt::Result,
) -> fmt::Result {
    chain(failure, formatter)?;
    for note in notes {
        formatter.write_str("\n")?;
        chain(note.as_ref(), formatter)?;
    }
    Ok(())
}

impl fmt::Display for StageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Leaf(message) => formatter.write_str(message),
            Self::Transparent(source) => fmt::Display::fmt(source, formatter),
            Self::Wrap { stage, .. } => formatter.write_str(stage),
            Self::WithNote { failure, notes } => {
                fmt_notes(failure, notes, formatter, |error, f| {
                    write!(f, "{}", Chain(error))
                })
            }
        }
    }
}

impl Error for StageError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Leaf(_) | Self::WithNote { .. } => None,
            Self::Transparent(source) => source.source(),
            Self::Wrap { source, .. } => Some(&**source),
        }
    }
}
