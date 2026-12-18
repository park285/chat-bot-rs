use chatbot_features::response::{AssistantResponse, SearchStatus, Source};
use chatbot_provider::ai::{Citation, CompletionResult};
use chatbot_provider::websearch::normalize_sources;

pub fn apply_search_metadata(response: &mut AssistantResponse, completion: &CompletionResult) {
    response
        .input_video_urls
        .clone_from(&completion.input_video_urls);
    if completion.web_search_grounding_failed {
        response.search_status = Some(SearchStatus::Unavailable);
        response.sources.clear();
        return;
    }
    if completion.web_search_calls < 1 {
        response.search_status = Some(SearchStatus::NotApplicable);
        response.sources.clear();
        return;
    }
    let has_videos = !response.input_video_urls.is_empty();
    response.sources = if !completion.citations.is_empty() {
        sources(&completion.citations)
    } else if has_videos {
        Vec::new()
    } else {
        let candidates: Vec<Citation> = response
            .sources
            .iter()
            .map(|source| Citation {
                title: source.title.clone(),
                url: source.url.clone(),
            })
            .collect();
        sources(&candidates)
    };
    response.search_status = Some(
        if !response.sources.is_empty() || (!completion.citations.is_empty() && !has_videos) {
            SearchStatus::WebSearchUsed
        } else if has_videos {
            SearchStatus::NotApplicable
        } else {
            SearchStatus::WebSearchNoResults
        },
    );
}

fn sources(citations: &[Citation]) -> Vec<Source> {
    normalize_sources(citations)
        .into_iter()
        .map(|citation| Source {
            title: citation.title,
            url: citation.url,
        })
        .collect()
}
