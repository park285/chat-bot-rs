use std::fmt;

use base64ct::{Base64, Encoding};
use chatbot_platform::plaintext;
use serde::Serialize;
use serde_json::{Map, Value, json};

use chatbot_provider::ai::{
    CompletionRequest, ConversationError, InlineImageError, InputImage, Role, Video, VideoClip,
    VideoProcessing, system_conversation,
};
use chatbot_provider::youtube;

const VIDEO_MIME: &str = "video/mp4";
const MEDIA_RESOLUTION_LOW: &str = "MEDIA_RESOLUTION_LOW";
const AGENTIC: &str = "AGENTIC";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThinkingLevel {
    #[default]
    Low,
    Medium,
    High,
}

impl ThinkingLevel {
    pub fn parse(value: &str) -> Option<Self> {
        match plaintext::lower(value.trim()).as_str() {
            "" | "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "LOW",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Vertex,
    Gemini,
}

#[derive(Debug)]
pub enum BuildError {
    Conversation(ConversationError),
    ImageNeedsUser,
    Image {
        index: usize,
        source: InlineImageError,
    },
    Video {
        index: usize,
        source: youtube::Error,
    },
    TooManyVideos,
    ClipRange(VideoClip),
    ClipInputs,
    ModelRequired,
    EmptySchema,
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        const CONTENTS: &str = "build vertex ai contents: ";
        const IMAGES: &str = "build vertex ai contents: append vertex ai inline images: ";
        const VIDEOS: &str = "build vertex ai video inputs: ";
        match self {
            Self::Conversation(_) => write!(formatter, "{CONTENTS}normalize conversation"),
            Self::ImageNeedsUser => write!(
                formatter,
                "{IMAGES}vertex ai image input requires a user message"
            ),
            Self::Image { index, .. } => {
                write!(formatter, "{IMAGES}vertex ai image input {index}")
            }
            Self::Video { index, .. } => write!(formatter, "{VIDEOS}video input {index}"),
            Self::TooManyVideos => write!(formatter, "{VIDEOS}{}", youtube::Error::TooManyVideos),
            Self::ClipRange(clip) => write!(
                formatter,
                "{VIDEOS}video clip {}-{} is not a forward range",
                chatbot_platform::duration::format(clip.start()),
                chatbot_platform::duration::format(clip.end())
            ),
            Self::ClipInputs => write!(
                formatter,
                "{VIDEOS}video clip requires exactly one static video input"
            ),
            Self::ModelRequired => formatter.write_str("vertex ai model is required"),
            Self::EmptySchema => formatter.write_str("vertex ai response JSON schema is empty"),
        }
    }
}

impl std::error::Error for BuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Conversation(error) => Some(error),
            Self::Image { source, .. } => Some(source),
            Self::Video { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Videos {
    pub urls: Vec<String>,
    pub has_static: bool,
    pub has_agentic: bool,
}

struct Content {
    user: bool,
    parts: Vec<Value>,
}

impl Content {
    fn wire(&self) -> Turn<'_> {
        Turn::Content {
            parts: &self.parts,
            role: if self.user { "user" } else { "model" },
        }
    }
}

#[derive(Serialize)]
struct TextPart<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct Instruction<'a> {
    parts: [TextPart<'a>; 1],
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Turn<'a> {
    Instruction(Instruction<'a>),
    Content {
        parts: &'a [Value],
        role: &'static str,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Body<'a> {
    contents: Vec<Turn<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation_config: Option<&'a Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<Instruction<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_config: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Value>,
}

struct VideoInput {
    url: String,
    processing: VideoProcessing,
}

pub struct Built {
    pub model: String,
    pub videos: Videos,
    system: Option<String>,
    contents: Vec<Content>,
    generation: Map<String, Value>,
    search: bool,
    kind: Kind,
}

pub fn build(
    request: &CompletionRequest,
    model: &str,
    thinking: ThinkingLevel,
    kind: Kind,
) -> Result<Built, BuildError> {
    let Turns {
        system,
        mut contents,
    } = contents(request)?;
    let videos = append_videos(&mut contents, request)?;
    let model = request.model.as_deref().unwrap_or_else(|| model.trim());
    if model.is_empty() {
        return Err(BuildError::ModelRequired);
    }
    let mut generation = Map::new();
    generation.insert(
        "thinkingConfig".to_owned(),
        json!({"thinkingLevel": thinking.as_str()}),
    );
    if kind == Kind::Vertex && !videos.urls.is_empty() {
        generation.insert("mediaResolution".to_owned(), json!(MEDIA_RESOLUTION_LOW));
    }
    if let Some(format) = &request.response_format {
        if format.schema.is_empty() {
            return Err(BuildError::EmptySchema);
        }
        generation.insert("responseMimeType".to_owned(), json!("application/json"));
        generation.insert(
            "responseJsonSchema".to_owned(),
            Value::Object(format.schema.clone()),
        );
    }
    Ok(Built {
        model: model.to_owned(),
        videos,
        system,
        contents,
        generation,
        search: request.web_search.allowed(),
        kind,
    })
}

impl Built {
    pub fn generation_body(&self) -> String {
        let mut body = self.common();
        body.system_instruction = self.system_instruction(Some("user"));
        if self.search && self.kind == Kind::Gemini {
            body.tool_config = Some(json!({"includeServerSideToolInvocations": true}));
        }
        encoded(&body)
    }

    pub fn count_body(&self) -> String {
        if self.kind == Kind::Gemini {
            let contents = self
                .system_instruction(Some("user"))
                .map(Turn::Instruction)
                .into_iter()
                .chain(self.contents.iter().map(Content::wire))
                .collect();
            return encoded(&Body {
                contents,
                generation_config: None,
                system_instruction: None,
                tool_config: None,
                tools: None,
            });
        }
        let mut body = self.common();
        body.system_instruction = self.system_instruction(None);
        encoded(&body)
    }

    fn common(&self) -> Body<'_> {
        Body {
            contents: self.contents.iter().map(Content::wire).collect(),
            generation_config: Some(&self.generation),
            system_instruction: None,
            tool_config: None,
            tools: self.search.then(|| json!([{"googleSearch": {}}])),
        }
    }

    fn system_instruction(&self, role: Option<&'static str>) -> Option<Instruction<'_>> {
        self.system.as_deref().map(|text| Instruction {
            parts: [TextPart { text }],
            role,
        })
    }
}

fn encoded(body: &impl Serialize) -> String {
    serde_json::to_string(body).expect("vertex ai request body serializes")
}

pub fn video_count_body(url: &str, clip: Option<VideoClip>, kind: Kind) -> String {
    let mut part = video_part(url);
    if let Some(clip) = clip {
        part.insert(
            "videoMetadata".to_owned(),
            Value::Object(clip_offsets(clip)),
        );
    }
    let mut body = Map::new();
    body.insert(
        "contents".to_owned(),
        json!([{"parts": [part], "role": "user"}]),
    );
    if kind == Kind::Vertex {
        body.insert(
            "generationConfig".to_owned(),
            json!({"mediaResolution": MEDIA_RESOLUTION_LOW}),
        );
    }
    encoded(&Value::Object(body))
}

fn text_part(text: &str) -> Value {
    if text.is_empty() {
        json!({})
    } else {
        json!({"text": text})
    }
}

struct Turns {
    system: Option<String>,
    contents: Vec<Content>,
}

fn contents(request: &CompletionRequest) -> Result<Turns, BuildError> {
    let conversation = system_conversation(&request.messages).map_err(BuildError::Conversation)?;
    let system = (!conversation.system.is_empty()).then(|| {
        conversation
            .system
            .iter()
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    });
    let mut contents: Vec<Content> = conversation
        .turns
        .iter()
        .map(|turn| Content {
            user: turn.role == Role::User,
            parts: vec![text_part(&turn.content)],
        })
        .collect();
    append_images(&mut contents, &request.input_images)?;
    Ok(Turns { system, contents })
}

fn append_images(contents: &mut [Content], images: &[InputImage]) -> Result<(), BuildError> {
    if images.is_empty() {
        return Ok(());
    }
    let last = contents
        .iter_mut()
        .rev()
        .find(|content| content.user)
        .ok_or(BuildError::ImageNeedsUser)?;
    for (index, image) in images.iter().enumerate() {
        let mime_type = image
            .inline_mime_type()
            .map_err(|source| BuildError::Image { index, source })?;
        last.parts.push(json!({"inlineData": {
            "data": Base64::encode_string(&image.data),
            "mimeType": mime_type,
        }}));
    }
    Ok(())
}

fn append_videos(
    contents: &mut [Content],
    request: &CompletionRequest,
) -> Result<Videos, BuildError> {
    let inputs = canonical_inputs(&request.videos)?;
    let mut videos = Videos::default();
    let Some(last) = contents.last_mut().filter(|_| !inputs.is_empty()) else {
        return Ok(videos);
    };
    validate_clip(request.video_clip, &inputs)?;
    let metadata = video_metadata(
        request.video_fps.filter(|fps| *fps > 0.0),
        request.video_clip,
    );
    for input in inputs {
        let mut part = video_part(&input.url);
        if input.processing == VideoProcessing::Agentic {
            part.insert("mediaProcessing".to_owned(), json!(AGENTIC));
            videos.has_agentic = true;
        } else {
            if let Some(metadata) = &metadata {
                part.insert("videoMetadata".to_owned(), metadata.clone());
            }
            videos.has_static = true;
        }
        last.parts.push(Value::Object(part));
        videos.urls.push(input.url);
    }
    Ok(videos)
}

fn video_part(url: &str) -> Map<String, Value> {
    let mut part = Map::new();
    part.insert(
        "fileData".to_owned(),
        json!({"fileUri": url, "mimeType": VIDEO_MIME}),
    );
    part
}

fn canonical_inputs(videos: &[Video]) -> Result<Vec<VideoInput>, BuildError> {
    let mut inputs: Vec<VideoInput> = Vec::new();
    for (index, video) in videos.iter().enumerate() {
        let url = youtube::canonical_url(&video.url)
            .map_err(|source| BuildError::Video { index, source })?;
        if inputs.iter().any(|input| input.url == url) {
            continue;
        }
        if inputs.len() == youtube::MAX_VIDEOS {
            return Err(BuildError::TooManyVideos);
        }
        inputs.push(VideoInput {
            url,
            processing: video.processing,
        });
    }
    Ok(inputs)
}

fn validate_clip(clip: Option<VideoClip>, inputs: &[VideoInput]) -> Result<(), BuildError> {
    let Some(clip) = clip else {
        return Ok(());
    };
    if clip.start() >= clip.end() {
        return Err(BuildError::ClipRange(clip));
    }
    match inputs {
        [only] if only.processing != VideoProcessing::Agentic => Ok(()),
        _ => Err(BuildError::ClipInputs),
    }
}

fn video_metadata(fps: Option<f64>, clip: Option<VideoClip>) -> Option<Value> {
    if fps.is_none() && clip.is_none() {
        return None;
    }
    let mut metadata = clip.map_or_default(clip_offsets);
    if let Some(fps) = fps.and_then(serde_json::Number::from_f64) {
        metadata.insert("fps".to_owned(), Value::Number(fps));
    }
    Some(Value::Object(metadata))
}

fn clip_offsets(clip: VideoClip) -> Map<String, Value> {
    let mut offsets = Map::new();
    for (name, offset) in [("startOffset", clip.start()), ("endOffset", clip.end())] {
        offsets.insert(
            name.to_owned(),
            json!(format!("{:.0}s", offset.as_secs_f64())),
        );
    }
    offsets
}
