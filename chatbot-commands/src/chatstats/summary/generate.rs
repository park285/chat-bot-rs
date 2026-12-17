use std::collections::HashMap;

use chatbot_platform::observability::Event;
use chatbot_platform::promptguard::{Enforcement, Source};
use chatbot_provider::ai::{CompletionRequest, Message, Role};
use tokio::time::{Instant, timeout_at};

use super::Summarizer;
use super::prompt::{Candidate, OMITTED_CONTENT, PromptMessage, prompt_messages_json};
use crate::answer::guarded;
use crate::chatstats::Scope;
use crate::chatstats::display::summary_text;
use crate::chatstats::failure::SummaryError;

const MESSAGES_PER_BATCH: usize = 32;
const SYSTEM_KEY: &str = "chat_summary.system";
const DEVELOPER_KEY: &str = "chat_summary.developer";
const USER_KEY: &str = "chat_summary.user";

pub(super) struct Prepared {
    request: CompletionRequest,
    protection: std::sync::Arc<chatbot_state::prompt::GenerationProtection>,
    messages: usize,
}

pub(super) struct Summary {
    pub(super) generated: String,
    pub(super) messages: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Deadlines {
    pub(super) generation: Instant,
    pub(super) finish: Instant,
}

async fn within_deadline<T>(
    deadline: Instant,
    work: impl Future<Output = T>,
) -> Result<T, SummaryError> {
    if Instant::now() >= deadline {
        return Err(SummaryError::Deadline);
    }
    timeout_at(deadline, work)
        .await
        .map_err(|_| SummaryError::Deadline)
}

fn speaker_index<'a>(
    speakers: &mut HashMap<&'a str, usize>,
    name: &'a str,
    fields: &mut Vec<String>,
    offset: usize,
) -> usize {
    *speakers.entry(name).or_insert_with(|| {
        let index = offset + fields.len();
        fields.push(name.to_owned());
        index
    })
}

impl Summarizer {
    async fn screen(
        &self,
        candidates: &mut [Candidate],
        deadline: Instant,
    ) -> Result<usize, SummaryError> {
        let mut speakers = HashMap::new();
        let mut blocked = Vec::with_capacity(2 * candidates.len());
        let mut indices = Vec::with_capacity(candidates.len());
        for batch in candidates.chunks(MESSAGES_PER_BATCH) {
            let mut fields = Vec::with_capacity(2 * batch.len());
            for candidate in batch {
                let name = candidate.source.speaker();
                let speaker = speaker_index(&mut speakers, name, &mut fields, blocked.len());
                indices.push((speaker, blocked.len() + fields.len()));
                fields.push(candidate.source.message().to_owned());
            }
            let results = within_deadline(
                deadline,
                self.guard
                    .blocked_fields(fields, Source::ChatLog, Enforcement::Persistent),
            )
            .await?
            .map_err(|_| SummaryError::GuardUnavailable)?;
            blocked.extend(results);
        }
        let mut rejected = 0;
        for (candidate, (speaker, message)) in candidates.iter_mut().zip(indices) {
            if blocked[speaker] {
                OMITTED_CONTENT.clone_into(&mut candidate.entry.speaker);
                rejected += 1;
            }
            if blocked[message] {
                OMITTED_CONTENT.clone_into(&mut candidate.entry.message);
                rejected += 1;
            }
        }
        Ok(rejected)
    }

    fn request(
        &self,
        scope: &Scope,
        entries: &[PromptMessage],
    ) -> Result<CompletionRequest, SummaryError> {
        let system = self
            .prompts
            .instruction(SYSTEM_KEY)
            .map_err(|source| SummaryError::Prompt("load chat summary system prompt", source))?;
        let developer = self
            .prompts
            .instruction(DEVELOPER_KEY)
            .map_err(|source| SummaryError::Prompt("load chat summary developer prompt", source))?;
        let count = entries.len().to_string();
        let messages_json = prompt_messages_json(entries);
        let user = self
            .prompts
            .render(
                USER_KEY,
                &[
                    ("roomId", scope.room_id()),
                    ("threadId", scope.prompt_thread()),
                    ("messageCount", &count),
                    ("messages_json", &messages_json),
                ],
            )
            .map_err(|source| SummaryError::Prompt("render chat summary user prompt", source))?;
        Ok(CompletionRequest {
            messages: vec![
                Message::new(Role::System, system),
                Message::new(Role::Developer, developer),
                Message::new(Role::User, user),
            ],
            cache_key: chatbot_provider::ai::specified(&scope.cache_key()),
            model: chatbot_provider::ai::specified(&self.model),
            ..CompletionRequest::default()
        })
    }

    pub(super) async fn prepare(
        &self,
        scope: &Scope,
        mut candidates: Vec<Candidate>,
        deadlines: Deadlines,
    ) -> Result<Prepared, SummaryError> {
        let rejected = self.screen(&mut candidates, deadlines.generation).await?;
        if rejected > 0 {
            tracing::warn!(rejected_fields = rejected, "chat_summary_content_omitted");
        }
        let entries: Vec<PromptMessage> = candidates
            .into_iter()
            .map(|candidate| candidate.entry)
            .collect();
        let request = self.request(scope, &entries)?;
        let protection = within_deadline(deadlines.generation, guarded::protect(&request.messages))
            .await?
            .map_err(SummaryError::Protection)?;
        Ok(Prepared {
            request,
            protection,
            messages: entries.len(),
        })
    }

    pub(super) async fn summarize(
        &self,
        prepared: Prepared,
        deadlines: Deadlines,
    ) -> Result<Summary, SummaryError> {
        let Prepared {
            request,
            protection,
            messages,
        } = prepared;
        let result = self
            .generator
            .generate(&request, deadlines.generation, None)
            .await
            .map_err(|source| {
                self.metrics.count(Event::BotGenerationFailure);
                SummaryError::Generation(source)
            })?;
        let text = summary_text(&result.text);
        let generated = within_deadline(
            deadlines.finish,
            guarded::check(&protection, move |protection| {
                protection.validate(&text).map(|()| text)
            }),
        )
        .await?
        .map_err(|_| SummaryError::OutputProtectionCanceled)?
        .map_err(SummaryError::Restricted)?;
        Ok(Summary {
            generated,
            messages,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use chatbot_platform::observability::Metrics;
    use chatbot_provider::ai::{CompletionResult, Generation, Generator};
    use chatbot_state::testsupport::{TempState, guard};
    use iris_client::RecentMessage;
    use tokio::time::Instant;

    use super::*;
    use crate::chatstats::summary::prompt::{PromptMessage, SourceMessage};
    use crate::chatstats::summary::{JobLimits, Summarizer};
    use crate::chatstats::tests::support::{
        FakeGenerator, JOB_TIMEOUT, MAX_QUEUE_AGE, SYSTEM_PROMPT, message, prompts,
    };
    use crate::chatstats::{Scope, SummaryCursors};

    struct AdvancingGenerator(Duration);

    impl Generator for AdvancingGenerator {
        fn generate<'a>(
            &'a self,
            _request: &'a CompletionRequest,
            _deadline: Instant,
            _operation: Option<&'a str>,
        ) -> Generation<'a> {
            let step = self.0;
            Box::pin(async move {
                tokio::time::advance(step).await;
                Ok(CompletionResult {
                    text: "요약 결과입니다.".to_owned(),
                    ..CompletionResult::default()
                })
            })
        }
    }

    async fn summarizer_with(generator: Arc<dyn Generator>) -> (TempState, Summarizer) {
        let state = TempState::open().await;
        let summarizer = Summarizer {
            generator,
            guard: guard(true, None),
            prompts: prompts(SYSTEM_PROMPT),
            metrics: Arc::new(Metrics::default()),
            cursors: SummaryCursors::new(Arc::clone(&state.db)),
            model: "gpt-test".to_owned(),
            limits: JobLimits::new(JOB_TIMEOUT, MAX_QUEUE_AGE).expect("positive limits"),
        };
        (state, summarizer)
    }

    fn one_candidate() -> Vec<Candidate> {
        let raw: RecentMessage = message(1, 7, "hello", 100);
        let source = SourceMessage::from_recent(&raw, "alice");
        let entry = PromptMessage::from_source(&source);
        vec![Candidate { source, entry }]
    }

    #[tokio::test]
    async fn summarize_returns_deadline_when_protection_budget_is_expired() {
        let (_state, summarizer) = summarizer_with(Arc::new(FakeGenerator::default())).await;
        let scope = Scope::new("1", "", "");
        let expired = Instant::now() - Duration::from_secs(1);
        let deadlines = Deadlines {
            generation: expired,
            finish: expired + Duration::from_secs(30),
        };
        let result = summarizer.prepare(&scope, one_candidate(), deadlines).await;
        assert!(matches!(result, Err(SummaryError::Deadline)));
    }

    #[tokio::test(start_paused = true)]
    async fn summarize_validates_within_finish_reserve_after_generation_budget_expires() {
        let (_state, summarizer) =
            summarizer_with(Arc::new(AdvancingGenerator(Duration::from_secs(15)))).await;
        let scope = Scope::new("1", "", "");
        let started = Instant::now();
        let deadlines = Deadlines {
            generation: started + Duration::from_secs(10),
            finish: started + Duration::from_secs(40),
        };
        let prepared = summarizer
            .prepare(&scope, one_candidate(), deadlines)
            .await
            .expect("prepare");
        let summary = summarizer
            .summarize(prepared, deadlines)
            .await
            .expect("finish reserve allows post-generation validation");
        assert_eq!(summary.generated, "요약 결과입니다.");
        assert_eq!(summary.messages, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn summarize_returns_deadline_when_finish_budget_is_expired() {
        let (_state, summarizer) =
            summarizer_with(Arc::new(AdvancingGenerator(Duration::from_secs(45)))).await;
        let scope = Scope::new("1", "", "");
        let started = Instant::now();
        let deadlines = Deadlines {
            generation: started + Duration::from_secs(10),
            finish: started + Duration::from_secs(40),
        };
        let prepared = summarizer
            .prepare(&scope, one_candidate(), deadlines)
            .await
            .expect("prepare");
        let result = summarizer.summarize(prepared, deadlines).await;
        assert!(matches!(result, Err(SummaryError::Deadline)));
    }
}
