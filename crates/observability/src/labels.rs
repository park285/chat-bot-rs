use super::answermetrics::{
    DeliveryPhase, FirstProgressOutcome, FirstProgressPhase, PromiseCorrectionStatus,
};
use super::family::Label;
use super::llmmetrics::{FailureReason, InputTokenPreflightOutcome, InputTokenPreflightReason};
use chatbot_platform::mention_digest::{
    ClaimResult, PolicyPhase, PolicyScope, RecordResult, Resolution, SendResult,
};

macro_rules! closed {
    ($($label:ident { $($variant:ident),+ $(,)? })+) => {
        $(
            #[derive(
                Clone, Copy, Debug, PartialEq, Eq, Hash,
                strum::Display, strum::EnumString, strum::IntoStaticStr,
            )]
            #[strum(const_into_str, serialize_all = "snake_case")]
            pub enum $label {
                $($variant),+
            }

            impl $label {
                pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            }
        )+
    };
}

closed! {
    CachePath {
        Request,
        Prewarm,
    }
    Lookup {
        Hit,
        Miss,
    }
    Eviction {
        Count,
        Bytes,
    }
    LoadOutcome {
        Hit,
        Loaded,
        Coalesced,
        Error,
    }
    GuardSource {
        UserPrompt,
        PromptBundle,
        SessionPatch,
        SessionContext,
        ChatLog,
        WebSearchResult,
        ImagePrompt,
    }
    GuardDecision {
        Allow,
        Review,
        Block,
    }
    EscalationStage {
        MutedCheck,
        Record,
    }
    FeedDegraded {
        Unknown,
        SchemaError,
        DecodeError,
    }
    ArtifactFormat {
        Html,
        Txt,
        Csv,
        Code,
    }
    ArtifactStatus {
        Fresh,
        Duplicate,
        Conflict,
        Error,
        Unknown,
        Unavailable,
    }
    ThreadBindingCode {
        Ptb01,
        Ptb02,
        Other,
    }
    AttemptOutcome {
        Succeeded,
        Failed,
        HeaderTimeout,
        Canceled,
    }
}

impl ThreadBindingCode {
    pub fn classify(sqlstate: &str) -> Self {
        [Self::Ptb01, Self::Ptb02]
            .into_iter()
            .find(|code| sqlstate.eq_ignore_ascii_case(code.into_str()))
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
                    <$label>::ALL[index].into_str()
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
