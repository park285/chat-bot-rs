#[cfg(test)]
mod tests;

use serde::Deserialize;
use serde_json::Value;

use super::citations::{extract, strip_tracking_params};
use super::error::{Error, Malformed};
use super::meter::Receipt;
use super::preset::{self, looks_like_tool_call_envelope, select_completion};
use super::stream::{
    Bounded, EnvelopeView, Handler, MAX_TEXT_BYTES, OUTPUT_TEXT_DELTA, RESPONSE_COMPLETED,
    delta_text, parse,
};
use super::wire::{
    Checked, CheckedList, CheckedText, OutputItem, ResponseUsage, Text, deserialize_checked_list,
    deserialize_checked_text, output_items, present,
};
use chatbot_provider::ai::llm::OutputError;
use chatbot_provider::ai::{Citation, CompletionResult};

const COMPLETED: &str = "completed";
const REFUSAL: &str = "refusal";

#[derive(Deserialize)]
pub struct CompletedEvent {
    #[serde(
        rename = "type",
        default,
        deserialize_with = "deserialize_checked_text"
    )]
    pub kind: CheckedText,
    #[serde(default)]
    pub delta: Option<Value>,
    #[serde(default)]
    pub error: Option<Value>,
    #[serde(default)]
    pub response: Checked<CompletedResponse>,
}

#[derive(Deserialize)]
pub struct CompletedResponse {
    #[serde(default, deserialize_with = "deserialize_checked_text")]
    pub model: CheckedText,
    #[serde(default, deserialize_with = "present")]
    pub status: Option<Text>,
    #[serde(default)]
    pub usage: Checked<ResponseUsage>,
    #[serde(default, deserialize_with = "deserialize_checked_text")]
    pub service_tier: CheckedText,
    #[serde(default, deserialize_with = "deserialize_checked_list")]
    pub output: CheckedList<Checked<OutputItem>>,
}

impl CompletedResponse {
    pub fn items(&self) -> Vec<&OutputItem> {
        output_items(self.output.as_ref().map(Vec::as_slice)).collect()
    }

    pub fn has_invalid_shape(&self) -> bool {
        self.model.is_invalid()
            || self.service_tier.is_invalid()
            || self.usage.is_invalid()
            || self.output.is_invalid()
            || self
                .output
                .as_ref()
                .is_some_and(|items| items.iter().any(Checked::is_invalid))
    }

    pub fn capture(&self, receipt: &mut Receipt) {
        let items = self.items();
        let usage = self.usage.as_ref();
        receipt.usage = preset::token_usage(usage);
        receipt.usage_reported = preset::usage_reported(usage);
        receipt.input_reported = usage.is_some_and(|usage| usage.input_tokens.0.is_some());
        receipt.search_requests = preset::completed_search_calls(&items);
        let (billing, unknown) =
            preset::billing(self.service_tier.as_str().unwrap_or_default(), &items);
        receipt.billing = billing;
        receipt.additional_cost_unknown = unknown;
        receipt.adopt_model(self.model.as_str().unwrap_or_default());
    }

    pub fn completed(&self) -> bool {
        self.status
            .as_ref()
            .is_none_or(|status| status.as_str() == COMPLETED)
    }
}

pub struct TextStream<'r> {
    receipt: &'r mut Receipt,
    text: Bounded,
    terminal_text: String,
    suppressed: bool,
    refused: bool,
    citations: Vec<Citation>,
}

impl<'r> TextStream<'r> {
    pub fn new(receipt: &'r mut Receipt) -> Self {
        Self {
            receipt,
            text: Bounded::default(),
            terminal_text: String::new(),
            suppressed: false,
            refused: false,
            citations: Vec::new(),
        }
    }

    fn completed(&mut self, event: CompletedEvent) -> Result<bool, Error> {
        let Checked::Valid(response) = event
            .response
            .into_option()
            .filter(|_| event.kind.as_str() == Some(RESPONSE_COMPLETED))
            .map_or(Checked::Absent, Checked::Valid)
        else {
            return Err(Error::Malformed(Malformed::Completed));
        };
        if response.has_invalid_shape() {
            return Err(Error::Malformed(Malformed::Completed));
        }
        response.capture(self.receipt);
        if !response.completed() {
            return Err(Error::Malformed(Malformed::Completed));
        }
        let items = response.items();
        self.refused = items
            .iter()
            .any(|item| item.parts().any(|part| part.kind.as_str() == REFUSAL));
        let selection = select_completion(&items);
        let terminal_text = selection.text.trim();
        self.suppressed = selection.provided && terminal_text.is_empty();
        self.citations = extract(&items, terminal_text);
        if terminal_text.len() > MAX_TEXT_BYTES {
            return Err(Error::OutputTooLarge);
        }
        terminal_text.clone_into(&mut self.terminal_text);
        Ok(true)
    }

    pub fn finish(self, terminal: bool) -> Result<CompletionResult, Error> {
        if !terminal {
            return Err(Error::StreamIncomplete);
        }
        if self.refused {
            return Err(Error::Output(OutputError::Refusal));
        }
        let searched = self.receipt.search_requests > 0;
        let mut text = self.terminal_text.trim();
        if text.is_empty() && searched {
            return Err(Error::Malformed(Malformed::MissingSearchOutput));
        }
        if text.is_empty() && self.suppressed {
            return Err(Error::Output(OutputError::Empty));
        }
        if text.is_empty() {
            text = self.text.as_str().trim();
        }
        let text = validated(text, searched)?;
        Ok(CompletionResult {
            text,
            citations: self.citations,
            ..self.receipt.completion()
        })
    }
}

pub fn validated(text: &str, searched: bool) -> Result<String, Error> {
    let text = text.trim();
    let text = if searched {
        strip_tracking_params(text)
    } else {
        text.to_owned()
    };
    if text.is_empty() || looks_like_tool_call_envelope(&text) {
        return Err(Error::Output(OutputError::Empty));
    }
    Ok(text)
}

impl Handler for TextStream<'_> {
    type Packet = CompletedEvent;

    fn view(packet: &Self::Packet) -> EnvelopeView<'_> {
        EnvelopeView {
            kind: packet.kind.as_str(),
            delta: packet.delta.as_ref(),
            error: packet.error.as_ref(),
        }
    }

    fn handles(&self, kind: &str) -> bool {
        matches!(kind, OUTPUT_TEXT_DELTA | RESPONSE_COMPLETED)
    }

    fn handle(&mut self, kind: &str, packet: Self::Packet) -> Result<bool, Error> {
        if kind == RESPONSE_COMPLETED {
            return self.completed(packet);
        }
        self.text.push(delta_text(&Self::view(&packet))?)?;
        Ok(false)
    }

    fn failure(&mut self, payload: &[u8], _code: Option<&str>) {
        let Some(Checked::Valid(response)) = parse::<CompletedEvent>(payload).map(|e| e.response)
        else {
            return;
        };
        response.capture(self.receipt);
        if response.output.is_absent() {
            self.receipt.additional_cost_unknown = true;
        }
    }
}
