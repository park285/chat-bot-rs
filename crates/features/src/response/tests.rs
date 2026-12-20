mod locale;
mod parser;
mod renderer;
mod videos;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{AssistantResponse, LabelCatalog, Mode, RenderContext, Renderer, SearchStatus, Source};

const LABELS: &str = include_str!("../../../../configs/ui_labels.yml");
const CONFIG: &str = include_str!("../../../../configs/response_renderer.yml");

fn catalog(labels: &str) -> LabelCatalog {
    LabelCatalog::from_yaml(labels).unwrap_or_else(|error| panic!("labels: {error}"))
}

fn renderer_with(config: &str, labels: &str) -> Renderer {
    Renderer::from_yaml(config, catalog(labels)).unwrap_or_else(|error| panic!("renderer: {error}"))
}

fn renderer() -> Renderer {
    renderer_with(CONFIG, LABELS)
}

fn render_time() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_775_380_278)
}

fn context(locale: &str) -> RenderContext {
    RenderContext {
        locale: locale.to_owned(),
        current_time: Some(render_time()),
    }
}

fn answer(body: &str, status: Option<SearchStatus>, sources: &[(&str, &str)]) -> AssistantResponse {
    AssistantResponse {
        response_mode: Mode::Answer,
        answer_body: body.to_owned(),
        artifact: None,
        search_status: status,
        sources: sources
            .iter()
            .map(|(title, url)| Source {
                title: (*title).to_owned(),
                url: (*url).to_owned(),
            })
            .collect(),
        input_video_urls: Vec::new(),
    }
}

fn rendered(renderer: &Renderer, response: &AssistantResponse, locale: &str) -> String {
    renderer
        .render(response, &context(locale))
        .unwrap_or_else(|error| panic!("render: {error}"))
}
