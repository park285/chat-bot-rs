use std::borrow::Cow;
use std::error::Error;
use std::fmt;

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
        stage: Cow<'static, str>,
        source: BoxError,
        note: BoxError,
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

    pub(super) fn with_note<E: Error + Send + Sync + 'static, N: Error + Send + Sync + 'static>(
        stage: impl Into<Cow<'static, str>>,
        source: E,
        note: N,
    ) -> Self {
        Self::WithNote {
            stage: stage.into(),
            source: Box::new(source),
            note: Box::new(note),
        }
    }
}

impl fmt::Display for StageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Leaf(message) => formatter.write_str(message),
            Self::Transparent(source) => fmt::Display::fmt(source, formatter),
            Self::Wrap { stage, .. } => formatter.write_str(stage),
            Self::WithNote {
                stage,
                source,
                note,
            } => {
                write!(
                    formatter,
                    "{stage}: {}\n{}",
                    chatbot_platform::errorchain::Chain(&**source),
                    chatbot_platform::errorchain::Chain(&**note)
                )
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
