use std::time::Duration;

use hyper::body::Bytes;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::error::{DurationError, VideoCountError};
use super::request;
use super::{Client, CountCall};
use chatbot_provider::ai::{CompletionRequest, VideoClip};
use chatbot_provider::youtube;

const MILLIS_PER_TOKEN: u64 = 10;

type Counted = Result<u64, VideoCountError>;

struct Distinct {
    canonical: Vec<String>,
    unique: Vec<String>,
}

struct VideoCount {
    model: String,
    url: String,
    clip: Option<VideoClip>,
    deadline: Instant,
}

impl Client {
    pub async fn estimate_video_durations(
        &self,
        request: &CompletionRequest,
        deadline: Instant,
    ) -> Result<Vec<Duration>, DurationError> {
        let model = request.model.as_deref().unwrap_or(self.model.as_str());
        if model.is_empty() {
            return Err(DurationError::ModelRequired);
        }
        let distinct = distinct(request)?;
        if request.video_clip.is_some() && distinct.unique.len() != 1 {
            return Err(DurationError::ClipInputs);
        }
        let mut tasks = JoinSet::new();
        for (index, url) in distinct.unique.iter().enumerate() {
            let client = self.clone();
            let count = VideoCount {
                model: model.to_owned(),
                url: url.clone(),
                clip: request.video_clip,
                deadline,
            };
            tasks.spawn(async move { (index, client.count_video(count).await) });
        }
        let tokens = collect(tasks, distinct.unique.len()).await?;
        Ok(distinct
            .canonical
            .iter()
            .map(|url| {
                let index = distinct
                    .unique
                    .iter()
                    .position(|unique| unique == url)
                    .unwrap_or_default();
                Duration::from_millis(tokens[index].saturating_mul(MILLIS_PER_TOKEN))
            })
            .collect())
    }

    async fn count_video(&self, count: VideoCount) -> Result<u64, VideoCountError> {
        let call = CountCall {
            model: &count.model,
            agentic: false,
            body: Bytes::from(request::video_count_body(&count.url, count.clip, self.kind)),
            deadline: count.deadline,
        };
        let total = self.count(call).await.map_err(VideoCountError::Provider)?;
        u64::try_from(total)
            .ok()
            .filter(|total| *total > 0)
            .ok_or(VideoCountError::Invalid)
    }
}

async fn collect(
    mut tasks: JoinSet<(usize, Counted)>,
    expected: usize,
) -> Result<Vec<u64>, DurationError> {
    let mut slots: Vec<Option<Counted>> = (0..expected).map(|_| None).collect();
    while let Some(joined) = tasks.join_next().await {
        let (index, counted) =
            joined.unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()));
        slots[index] = Some(counted);
    }
    let mut tokens = Vec::with_capacity(expected);
    let mut errors = Vec::new();
    for counted in slots
        .into_iter()
        .map(|slot| slot.expect("every spawned count reports once"))
    {
        match counted {
            Ok(total) => tokens.push(total),
            Err(error) => errors.push(error),
        }
    }
    if errors.is_empty() {
        Ok(tokens)
    } else {
        Err(DurationError::Counts(errors))
    }
}

fn distinct(request: &CompletionRequest) -> Result<Distinct, DurationError> {
    let mut distinct = Distinct {
        canonical: Vec::with_capacity(request.videos.len()),
        unique: Vec::new(),
    };
    for (index, video) in request.videos.iter().enumerate() {
        let url = youtube::canonical_url(&video.url)
            .map_err(|source| DurationError::Video { index, source })?;
        distinct.canonical.push(url.clone());
        if distinct.unique.contains(&url) {
            continue;
        }
        if distinct.unique.len() == youtube::MAX_VIDEOS {
            return Err(DurationError::TooManyVideos);
        }
        distinct.unique.push(url);
    }
    Ok(distinct)
}
