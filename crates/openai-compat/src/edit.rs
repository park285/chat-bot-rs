use std::fmt::Write as _;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use chatbot_observability::analytics::{Billing, ImageUsage};
use chatbot_platform::mediatype::parse_media_type;
use serde::Deserialize;
use serde_json::Value;

use super::error::{Error, InvalidRequest, Malformed};
use super::image::{decode_base64, mime_type, output_format};
use super::meter::Receipt;
use super::payload::sniff_image;
use super::stream::{EnvelopeView, Handler, refusal_from_code};
use super::wire::{
    Checked, CheckedInt, CheckedText, deserialize_checked_int, deserialize_checked_text,
};
use chatbot_provider::ai::{ImageGenerationRequest, ImageGenerationResult, InputImage, TokenUsage};

pub const EDIT_COMPLETED: &str = "image_edit.completed";

pub struct Multipart {
    pub body: Vec<u8>,
    pub content_type: String,
}

pub fn validate(request: &ImageGenerationRequest) -> Result<&InputImage, Error> {
    if request.prompt.trim().is_empty() {
        return Err(Error::InvalidRequest(InvalidRequest::EmptyPrompt));
    }
    let [image] = request.input_images.as_slice() else {
        return Err(Error::InvalidRequest(InvalidRequest::EditImageCount));
    };
    if image.data.is_empty() {
        return Err(Error::InvalidRequest(InvalidRequest::EditImageCount));
    }
    if request.model.is_none() {
        return Err(Error::InvalidRequest(InvalidRequest::EditModelEmpty));
    }
    Ok(image)
}

fn file_metadata(image: &InputImage) -> Result<(&'static str, &'static str), Error> {
    let declared = image.mime_type.trim();
    let raw = if declared.is_empty() {
        sniff_image(&image.data)
    } else {
        declared
    };
    let media_type =
        parse_media_type(raw).map_err(|_| Error::InvalidRequest(InvalidRequest::EditMediaType))?;
    match media_type.as_str() {
        "image/png" => Ok(("image/png", "input.png")),
        "image/jpeg" | "image/jpg" => Ok(("image/jpeg", "input.jpg")),
        "image/webp" => Ok(("image/webp", "input.webp")),
        _ => Err(Error::InvalidRequest(InvalidRequest::EditMediaType)),
    }
}

pub fn multipart(request: &ImageGenerationRequest, image: &InputImage) -> Result<Multipart, Error> {
    let (mime_type, filename) = file_metadata(image)?;
    let mut nonce = [0_u8; 30];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| Error::InvalidRequest(InvalidRequest::Body))?;
    let boundary = nonce
        .iter()
        .fold(String::with_capacity(60), |mut boundary, byte| {
            let _ = write!(boundary, "{byte:02x}");
            boundary
        });
    let fields = [
        ("model", request.model.as_deref().unwrap_or_default()),
        ("prompt", request.prompt.trim()),
        ("size", request.size.as_deref().unwrap_or("1024x1024")),
        ("quality", request.quality.as_deref().unwrap_or("high")),
        (
            "moderation",
            request.moderation.as_deref().unwrap_or_default(),
        ),
        ("output_format", output_format(request)),
        ("stream", "true"),
    ];
    let mut body = Vec::with_capacity(image.data.len() + 1024);
    for (name, value) in fields.into_iter().filter(|(_, value)| !value.is_empty()) {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{filename}\"\r\nContent-Type: {mime_type}\r\n\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(&image.data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok(Multipart {
        body,
        content_type: format!("multipart/form-data; boundary={boundary}"),
    })
}

#[derive(Deserialize)]
pub struct EditCompleted {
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
    #[serde(default, deserialize_with = "deserialize_checked_text")]
    b64_json: CheckedText,
    #[serde(default)]
    usage: Checked<EditUsage>,
}

#[derive(Deserialize)]
struct EditUsage {
    #[serde(default, deserialize_with = "deserialize_checked_int")]
    input_tokens: CheckedInt,
    #[serde(default, deserialize_with = "deserialize_checked_int")]
    output_tokens: CheckedInt,
    #[serde(default, deserialize_with = "deserialize_checked_int")]
    total_tokens: CheckedInt,
    #[serde(default)]
    input_tokens_details: Option<Value>,
}

pub struct EditStream<'r> {
    receipt: &'r mut Receipt,
    image: Option<String>,
    pub refusal: Option<String>,
}

impl<'r> EditStream<'r> {
    pub const fn new(receipt: &'r mut Receipt) -> Self {
        Self {
            receipt,
            image: None,
            refusal: None,
        }
    }

    pub fn finish(
        self,
        outcome: Result<(), Error>,
        format: &str,
    ) -> Result<ImageGenerationResult, Error> {
        match outcome {
            Err(_) if self.refusal.is_some() => return Err(Error::Refused(None)),
            Err(Error::Malformed(Malformed::EventTooLarge)) => return Err(Error::OutputTooLarge),
            Err(error) => return Err(error),
            Ok(()) => {}
        }
        let encoded = self.image.ok_or(Error::ImageStreamIncomplete)?;
        let image = decode_base64(encoded.trim())
            .filter(|image| !image.is_empty())
            .ok_or(Error::Malformed(Malformed::Image))?;
        Ok(ImageGenerationResult {
            usage: self.receipt.usage,
            usage_reported: self.receipt.usage_reported,
            billing: self.receipt.billing.clone(),
            text: String::new(),
            image_data: image,
            mime_type: mime_type(format).to_owned(),
            model: self.receipt.model.clone(),
        })
    }
}

fn image_billing(details: Option<&Value>) -> Billing {
    let tokens = |key: &str| {
        details
            .and_then(|details| details.get(key))
            .and_then(Value::as_i64)
    };
    match (tokens("text_tokens"), tokens("image_tokens")) {
        (Some(text_input), Some(image_input)) => Billing {
            image: Some(ImageUsage {
                text_input,
                image_input,
                image_output: None,
            }),
            ..Billing::default()
        },
        _ => Billing::default(),
    }
}

impl Handler for EditStream<'_> {
    type Packet = EditCompleted;

    fn view(packet: &Self::Packet) -> EnvelopeView<'_> {
        EnvelopeView {
            kind: packet.kind.as_str(),
            delta: packet.delta.as_ref(),
            error: packet.error.as_ref(),
        }
    }

    fn handles(&self, kind: &str) -> bool {
        kind == EDIT_COMPLETED
    }

    fn handle(&mut self, _: &str, event: Self::Packet) -> Result<bool, Error> {
        let usage = match event.usage {
            Checked::Valid(usage) => Some(usage),
            Checked::Absent => None,
            Checked::Invalid => return Err(Error::Malformed(Malformed::Image)),
        };
        if let Some(usage) = usage {
            if usage.input_tokens.is_invalid()
                || usage.output_tokens.is_invalid()
                || usage.total_tokens.is_invalid()
            {
                return Err(Error::Malformed(Malformed::Image));
            }
            self.receipt.usage_reported = matches!(usage.input_tokens, Checked::Valid(_))
                && matches!(usage.output_tokens, Checked::Valid(_));
            self.receipt.usage = TokenUsage {
                input: usage.input_tokens.into_option().unwrap_or_default(),
                output: usage.output_tokens.into_option().unwrap_or_default(),
                total: usage.total_tokens.into_option().unwrap_or_default(),
                ..TokenUsage::default()
            };
            self.receipt.billing = image_billing(usage.input_tokens_details.as_ref());
            self.receipt.additional_cost_unknown = self.receipt.billing.image.is_none();
        }
        let encoded = match event.b64_json {
            Checked::Valid(encoded) => encoded,
            Checked::Absent => String::new(),
            Checked::Invalid => return Err(Error::Malformed(Malformed::Image)),
        };
        self.image = Some(encoded);
        Ok(true)
    }

    fn failure(&mut self, _payload: &[u8], code: Option<&str>) {
        self.refusal = refusal_from_code(code);
    }
}
