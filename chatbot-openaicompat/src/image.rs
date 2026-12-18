use base64ct::{Base64, Encoding as _};
use chatbot_platform::digest::sha256;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::error::{Error, Malformed};
use super::meter::Receipt;
use super::payload::input_image;
use super::preset::{self, select_completion};
use super::stream::{
    Bounded, EnvelopeView, Handler, OUTPUT_TEXT_DELTA, RESPONSE_COMPLETED, delta_text,
    refusal_from_code,
};
use super::wire::{
    Checked, CheckedText, Object, OutputItem, Parts, ResponseUsage, Text, deserialize_checked_text,
};
use chatbot_provider::ai::{ImageGenerationRequest, ImageGenerationResult};

const ITEM_DONE: &str = "response.output_item.done";
const IMAGE_CALL: &str = "image_generation_call";
const MESSAGE: &str = "message";
const COMPLETED: &str = "completed";

pub fn output_format(request: &ImageGenerationRequest) -> &str {
    request.output_format.as_deref().unwrap_or("png")
}

pub fn mime_type(output_format: &str) -> &'static str {
    match chatbot_platform::plaintext::lower(output_format.trim()).as_str() {
        "jpeg" | "jpg" => "image/jpeg",
        "webp" => "image/webp",
        _ => "image/png",
    }
}

pub fn body(request: &ImageGenerationRequest, model: &str) -> Value {
    let mut content = vec![json!({ "type": "input_text", "text": request.prompt.trim() })];
    content.extend(request.input_images.iter().filter_map(input_image));
    let mut tool = Map::new();
    tool.insert("type".into(), json!("image_generation"));
    tool.insert(
        "action".into(),
        json!(request.action.as_deref().unwrap_or("generate")),
    );
    tool.insert("output_format".into(), json!(output_format(request)));
    tool.insert(
        "quality".into(),
        json!(request.quality.as_deref().unwrap_or("high")),
    );
    tool.insert(
        "size".into(),
        json!(request.size.as_deref().unwrap_or("1024x1024")),
    );
    for (key, value) in [
        ("input_fidelity", &request.input_fidelity),
        ("moderation", &request.moderation),
    ] {
        if let Some(value) = value {
            tool.insert(key.into(), json!(value));
        }
    }
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("store".into(), json!(false));
    body.insert("stream".into(), json!(true));
    body.insert("parallel_tool_calls".into(), json!(false));
    body.insert(
        "input".into(),
        json!([{ "role": "user", "content": content }]),
    );
    body.insert("tools".into(), json!([tool]));
    body.insert("tool_choice".into(), json!({ "type": "image_generation" }));
    if let Some(instructions) = &request.instructions {
        body.insert("instructions".into(), json!(instructions));
    }
    Value::Object(body)
}

pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    if text.contains(['\r', '\n']) {
        let compact: String = text
            .chars()
            .filter(|letter| !matches!(letter, '\r' | '\n'))
            .collect();
        return Base64::decode_vec(&compact).ok();
    }
    Base64::decode_vec(text).ok()
}

#[derive(Deserialize)]
pub struct ImageEvent {
    #[serde(
        rename = "type",
        default,
        deserialize_with = "deserialize_checked_text"
    )]
    kind: CheckedText,
    #[serde(default)]
    delta: Option<Value>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    item: Checked<OutputItem>,
    #[serde(default)]
    response: Checked<CompletedResponse>,
}

#[derive(Deserialize)]
struct CompletedResponse {
    #[serde(default)]
    id: Text,
    #[serde(default)]
    status: Text,
    #[serde(default)]
    model: Text,
    #[serde(default)]
    usage: Object<ResponseUsage>,
    #[serde(default)]
    output: Parts<OutputItem>,
}

pub struct ImageStream<'r> {
    receipt: &'r mut Receipt,
    mime_type: &'static str,
    text: Bounded,
    image: Vec<u8>,
    image_result_digest: Option<[u8; 32]>,
    completed: bool,
    suppressed: bool,
    pub refusal: Option<String>,
}

impl<'r> ImageStream<'r> {
    pub fn new(receipt: &'r mut Receipt, output_format: &str) -> Self {
        Self {
            receipt,
            mime_type: mime_type(output_format),
            text: Bounded::default(),
            image: Vec::new(),
            image_result_digest: None,
            completed: false,
            suppressed: false,
            refusal: None,
        }
    }

    fn item_done(&mut self, event: ImageEvent) -> Result<(), Error> {
        if event.kind.as_str() != Some(ITEM_DONE) {
            return Err(Error::Malformed(Malformed::Image));
        }
        let item = match event.item {
            Checked::Valid(item) => item,
            Checked::Absent => return Ok(()),
            Checked::Invalid => return Err(Error::Malformed(Malformed::Image)),
        };
        if item.is(IMAGE_CALL) {
            if final_result(&item) {
                self.image = decode_base64(item.result.as_str())
                    .ok_or(Error::Malformed(Malformed::Image))?;
                self.image_result_digest = Some(sha256(item.result.as_str().as_bytes()));
            }
            return Ok(());
        }
        if item.is(MESSAGE) {
            let selection = select_completion(&[&item]);
            if selection.provided {
                self.suppressed = selection.text.trim().is_empty();
            }
            if self.suppressed {
                self.text.clear();
            } else if self.text.as_str().is_empty() {
                self.text.push(&selection.text)?;
            }
        }
        Ok(())
    }

    fn completed(&mut self, event: ImageEvent) -> Result<bool, Error> {
        let response = match event.response {
            Checked::Valid(response)
                if event.kind.as_str() == Some(RESPONSE_COMPLETED)
                    && !response.id.as_str().trim().is_empty()
                    && response.status.as_str() == COMPLETED
                    && response.output.0.is_some() =>
            {
                response
            }
            _ => return Err(Error::Malformed(Malformed::Completed)),
        };
        let items: Vec<&OutputItem> = response.output.0.iter().flatten().collect();
        let selection = select_completion(&items);
        if selection.provided {
            self.suppressed = selection.text.trim().is_empty();
        }
        if selection.provided || self.suppressed {
            self.text.clear();
        }
        let usage = response.usage.0.as_ref();
        self.receipt.usage = preset::token_usage(usage);
        self.receipt.usage_reported = preset::usage_reported(usage);
        self.receipt.adopt_model(response.model.as_str());
        if self.text.as_str().is_empty() {
            self.text.push(&selection.text)?;
        }
        if let Some(image) = completed_image(&items, self.image_result_digest)?
            && self.image.is_empty()
        {
            self.image = image;
        }
        self.completed = true;
        Ok(true)
    }

    pub fn finish(self, outcome: Result<(), Error>) -> Result<ImageGenerationResult, Error> {
        match outcome {
            Err(_) if self.refusal.is_some() => return Err(Error::Refused(None)),
            Err(error) => return Err(error),
            Ok(()) => {}
        }
        if !self.completed {
            return Err(Error::ImageStreamIncomplete);
        }
        if self.image.is_empty() {
            return Err(Error::NoImage);
        }
        Ok(ImageGenerationResult {
            usage: self.receipt.usage,
            usage_reported: self.receipt.usage_reported,
            billing: self.receipt.billing.clone(),
            text: self.text.as_str().trim().to_owned(),
            image_data: self.image,
            mime_type: self.mime_type.to_owned(),
            model: self.receipt.model.clone(),
        })
    }
}

fn final_result(item: &OutputItem) -> bool {
    let status = item.status.as_str().trim();
    (status.is_empty() || status == COMPLETED) && !item.result.as_str().trim().is_empty()
}

fn completed_image(
    items: &[&OutputItem],
    received: Option<[u8; 32]>,
) -> Result<Option<Vec<u8>>, Error> {
    let mut image = None;
    for item in items.iter().filter(|item| item.is(IMAGE_CALL)) {
        let result = item.result.as_str();
        if chatbot_platform::plaintext::fold_eq_ascii(item.status.as_str().trim(), "failed") {
            if !result.trim().is_empty() {
                return Err(Error::Malformed(Malformed::Image));
            }
            continue;
        }
        if result.trim().is_empty() {
            return Err(Error::Malformed(Malformed::Image));
        }
        if received.is_some_and(|digest| sha256(result.as_bytes()) == digest) {
            continue;
        }
        let decoded = decode_base64(result).ok_or(Error::Malformed(Malformed::Image))?;
        image.get_or_insert(decoded);
    }
    Ok(image)
}

impl Handler for ImageStream<'_> {
    type Packet = ImageEvent;

    fn view(packet: &Self::Packet) -> EnvelopeView<'_> {
        EnvelopeView {
            kind: packet.kind.as_str(),
            delta: packet.delta.as_ref(),
            error: packet.error.as_ref(),
        }
    }

    fn handles(&self, kind: &str) -> bool {
        matches!(kind, OUTPUT_TEXT_DELTA | ITEM_DONE | RESPONSE_COMPLETED)
    }

    fn handle(&mut self, kind: &str, packet: Self::Packet) -> Result<bool, Error> {
        match kind {
            RESPONSE_COMPLETED => self.completed(packet),
            ITEM_DONE => self.item_done(packet).map(|()| false),
            _ => {
                self.text.push(delta_text(&Self::view(&packet))?)?;
                Ok(false)
            }
        }
    }

    fn failure(&mut self, _payload: &[u8], code: Option<&str>) {
        self.refusal = refusal_from_code(code);
    }
}
