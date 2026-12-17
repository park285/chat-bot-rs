use chatbot_provider::ai::{CompletionRequest, InputTokenCounter};
use tokio::time::{Instant, timeout_at};

use super::Engine;
use crate::answer::Runtime;
use crate::answer::failure::{CountError, GenerationFailure};
use crate::answer::memory::Memory;
use crate::answer::video::{
    MIN_VIDEO_FPS, VideoError, VideoInputs, fitted_fps, fps_target, select_processing,
    static_fps_cap, use_static_processing, video_inputs,
};

impl<R: Runtime, M: Memory> Engine<'_, R, M> {
    pub(super) fn video_inputs(&self) -> Result<Option<VideoInputs>, GenerationFailure> {
        let Some(inputs) = video_inputs(self.question.prompt).map_err(GenerationFailure::Video)?
        else {
            return Ok(None);
        };
        if !self.controller.parts.generator.supports_video_input() {
            return Err(GenerationFailure::Video(VideoError::Unsupported));
        }
        if self.counter().is_none() {
            return Err(GenerationFailure::Video(VideoError::PreflightRequired));
        }
        Ok(Some(inputs))
    }

    pub(super) async fn select_video_processing(
        &self,
        request: &mut CompletionRequest,
    ) -> Result<(), GenerationFailure> {
        let Some(estimator) = self.controller.parts.generator.video_estimator() else {
            return Ok(());
        };
        let started = Instant::now();
        let estimated = timeout_at(
            self.deadline,
            estimator.estimate_video_durations(request, self.deadline),
        )
        .await
        .map_err(|_| CountError::Deadline)
        .and_then(|result| result.map_err(CountError::Provider));
        let durations = match estimated {
            Ok(durations) if durations.len() == request.videos.len() => durations,
            Ok(durations) => {
                let error = VideoError::EstimateCount {
                    estimates: durations.len(),
                    videos: request.videos.len(),
                };
                self.log_estimate_failure(started, &error, "unknown");
                return Err(GenerationFailure::Video(error));
            }
            Err(error) => {
                self.log_count_outcome("video_duration_estimate_failed", started, &error);
                return Err(GenerationFailure::Video(match error {
                    CountError::Provider(source) => VideoError::Estimate(source),
                    CountError::Deadline => VideoError::EstimateDeadline,
                }));
            }
        };
        let agentic = select_processing(
            &mut request.videos,
            &durations,
            request.video_clip.is_some(),
        );
        if agentic == 0 {
            request.video_fps = static_fps_cap(&request.videos);
        }
        self.log_selection(request, started, agentic);
        Ok(())
    }

    fn log_estimate_failure(&self, started: Instant, error: &VideoError, reason: &'static str) {
        stage!(
            info,
            self.question.context,
            self.question.kind,
            "video_duration_estimate_failed",
            elapsed = ?started.elapsed(),
            reason,
            error = error as &(dyn std::error::Error + 'static)
        );
        tracing::warn!(
            reason,
            error = error as &(dyn std::error::Error + 'static),
            "video_duration_estimate_failed"
        );
    }

    fn log_selection(&self, request: &CompletionRequest, started: Instant, agentic: usize) {
        let total: u64 = request
            .videos
            .iter()
            .filter_map(|video| video.duration)
            .map(|duration| duration.as_secs())
            .sum();
        let clip = request.video_clip;
        stage!(
            info,
            self.question.context,
            self.question.kind,
            "video_processing_selected",
            elapsed = ?started.elapsed(),
            video_duration_seconds.total = total,
            video_duration_seconds.count = request.videos.len(),
            agentic_videos = agentic,
            static_videos = request.videos.len() - agentic,
            video_fps = request.video_fps.unwrap_or_default(),
            video_clip_start_seconds = clip.map(|clip| clip.start().as_secs()),
            video_clip_end_seconds = clip.map(|clip| clip.end().as_secs())
        );
    }

    pub(super) async fn fit_video_frames(
        &self,
        counter: &dyn InputTokenCounter,
        request: &mut CompletionRequest,
        default_tokens: i64,
    ) -> Result<i64, GenerationFailure> {
        if request.videos.is_empty() {
            return Ok(default_tokens);
        }
        let model = request.model.as_deref().unwrap_or_default();
        let limit = self.controller.parts.memory.admission_limit(model);
        if limit <= 0 || default_tokens < limit {
            return Ok(default_tokens);
        }
        let mut default_tokens = default_tokens;
        if request.has_agentic_video() {
            let static_tokens = self
                .switch_to_static(counter, request, default_tokens)
                .await?;
            if static_tokens < limit {
                return Ok(static_tokens);
            }
            default_tokens = static_tokens;
        }
        let start_fps = request.video_fps.unwrap_or(1.0);
        if start_fps <= MIN_VIDEO_FPS {
            return Ok(default_tokens);
        }
        request.video_fps = Some(MIN_VIDEO_FPS);
        let min_tokens = self
            .counted(counter, request, "count input tokens at minimum video fps")
            .await?;
        let mut fitted_tokens = min_tokens;
        let fps = fitted_fps(default_tokens, min_tokens, start_fps, fps_target(limit));
        if fps > MIN_VIDEO_FPS {
            request.video_fps = Some(fps);
            fitted_tokens = self
                .counted(counter, request, "count input tokens at fitted video fps")
                .await?;
        }
        stage!(
            info,
            self.question.context,
            self.question.kind,
            "video_fps_fitted",
            video_fps = request.video_fps.unwrap_or_default(),
            default_input_tokens = default_tokens,
            input_tokens = fitted_tokens,
            admission_limit = limit
        );
        Ok(fitted_tokens)
    }

    async fn switch_to_static(
        &self,
        counter: &dyn InputTokenCounter,
        request: &mut CompletionRequest,
        agentic_tokens: i64,
    ) -> Result<i64, GenerationFailure> {
        let model = request.model.as_deref().unwrap_or_default();
        let limit = self.controller.parts.memory.admission_limit(model);
        request.video_fps = use_static_processing(&mut request.videos);
        let static_tokens = self
            .counted(
                counter,
                request,
                "count input tokens with static video processing",
            )
            .await?;
        stage!(
            info,
            self.question.context,
            self.question.kind,
            "video_agentic_switched_to_static",
            agentic_input_tokens = agentic_tokens,
            input_tokens = static_tokens,
            video_fps = request.video_fps.unwrap_or_default(),
            admission_limit = limit
        );
        Ok(static_tokens)
    }

    async fn counted(
        &self,
        counter: &dyn InputTokenCounter,
        request: &CompletionRequest,
        step: &'static str,
    ) -> Result<i64, GenerationFailure> {
        self.count(counter, request)
            .await
            .map_err(|error| GenerationFailure::Count { step, error })
    }
}
