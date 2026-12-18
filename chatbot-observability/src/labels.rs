use std::fmt;

use super::answermetrics::{
    DeliveryPhase, FirstProgressOutcome, FirstProgressPhase, PromiseCorrectionStatus,
};
use super::family::Label;
use super::llmmetrics::{FailureReason, InputTokenPreflightOutcome, InputTokenPreflightReason};
use chatbot_platform::mention_digest::{
    ClaimResult, PolicyPhase, PolicyScope, RecordResult, Resolution, SendResult,
};

macro_rules! closed {
    ($($label:ident { $($variant:ident => $value:literal),+ $(,)? })+) => {
        $(
            #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
            pub enum $label {
                $($variant),+
            }

            impl $label {
                pub const ALL: &'static [Self] = &[$(Self::$variant),+];

                pub const fn as_str(self) -> &'static str {
                    match self {
                        $(Self::$variant => $value),+
                    }
                }

                pub fn parse(raw: &str) -> Option<Self> {
                    Self::ALL.iter().copied().find(|label| label.as_str() == raw)
                }
            }

            impl fmt::Display for $label {
                fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                    formatter.write_str(self.as_str())
                }
            }
        )+
    };
}

closed! {
    CachePath {
        Request => "request",
        Prewarm => "prewarm",
    }
    Lookup {
        Hit => "hit",
        Miss => "miss",
    }
    Eviction {
        Count => "count",
        Bytes => "bytes",
    }
    LoadOutcome {
        Hit => "hit",
        Loaded => "loaded",
        Coalesced => "coalesced",
        Error => "error",
    }
    GuardSource {
        UserPrompt => "user_prompt",
        PromptBundle => "prompt_bundle",
        SessionPatch => "session_patch",
        SessionContext => "session_context",
        ChatLog => "chat_log",
        WebSearchResult => "web_search_result",
        ImagePrompt => "image_prompt",
    }
    GuardDecision {
        Allow => "allow",
        Review => "review",
        Block => "block",
    }
    EscalationStage {
        MutedCheck => "muted_check",
        Record => "record",
    }
    FeedDegraded {
        Unknown => "unknown",
        SchemaError => "schema_error",
        DecodeError => "decode_error",
    }
    GroundingStatus {
        Succeeded => "succeeded",
        NoSearch => "no_search",
        Failed => "failed",
    }
    ArtifactFormat {
        Html => "html",
        Txt => "txt",
        Csv => "csv",
        Code => "code",
    }
    ArtifactStatus {
        Fresh => "fresh",
        Duplicate => "duplicate",
        Conflict => "conflict",
        Error => "error",
        Unknown => "unknown",
        Unavailable => "unavailable",
    }
    ThreadBindingCode {
        Ptb01 => "ptb01",
        Ptb02 => "ptb02",
        Other => "other",
    }
    AttemptOutcome {
        Succeeded => "succeeded",
        Failed => "failed",
        HeaderTimeout => "header_timeout",
        Canceled => "canceled",
    }
}

impl ThreadBindingCode {
    pub fn classify(sqlstate: &str) -> Self {
        [Self::Ptb01, Self::Ptb02]
            .into_iter()
            .find(|code| sqlstate.eq_ignore_ascii_case(code.as_str()))
            .unwrap_or(Self::Other)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CacheHit(pub bool);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GuardEvaluation {
    pub source: GuardSource,
    pub decision: GuardDecision,
    pub cache_hit: bool,
}

impl Label for CacheHit {
    const NAME: &'static str = "cache_hit";
    const COUNT: usize = 2;

    fn index(self) -> usize {
        usize::from(self.0)
    }

    fn value(index: usize) -> &'static str {
        if index == 0 { "false" } else { "true" }
    }
}

macro_rules! label {
    ($($label:ty => $name:literal),+ $(,)?) => {
        $(
            impl Label for $label {
                const NAME: &'static str = $name;
                const COUNT: usize = <$label>::ALL.len();

                fn index(self) -> usize {
                    self as usize
                }

                fn value(index: usize) -> &'static str {
                    <$label>::ALL[index].as_str()
                }
            }
        )+
    };
}

label! {
    GuardSource => "source",
    GuardDecision => "decision",
    EscalationStage => "stage",
    FeedDegraded => "status",
    ArtifactFormat => "format",
    ArtifactStatus => "status",
    ThreadBindingCode => "code",
    AttemptOutcome => "outcome",
    PromiseCorrectionStatus => "status",
    DeliveryPhase => "phase",
    FirstProgressPhase => "phase",
    FirstProgressOutcome => "outcome",
    FailureReason => "reason",
    InputTokenPreflightOutcome => "outcome",
    InputTokenPreflightReason => "reason",
    RecordResult => "result",
    Resolution => "reason",
    ClaimResult => "result",
    SendResult => "result",
    PolicyPhase => "phase",
    PolicyScope => "scope",
    CachePath => "path",
    Lookup => "result",
    Eviction => "reason",
    LoadOutcome => "outcome",
}
