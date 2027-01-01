#[cfg(test)]
mod tests;

use llm::openai::parse;
use llm::openai::wire::{Checked, CompletedEvent, CompletedResponse, OutputItem, output_items};

use super::citations::{extract, strip_tracking_params};
use super::error::{Error, Malformed};
use super::meter::Receipt;
use super::preset::{self, looks_like_tool_call_envelope, select_completion};
use super::stream::{Bounded, MAX_TEXT_BYTES};
use chatbot_provider::ai::llm::OutputError;
use chatbot_provider::ai::{Citation, CompletionResult};
use llm::openai::stream::{
    EnvelopeView, Handler, OUTPUT_TEXT_DELTA, RESPONSE_COMPLETED, delta_text,
};

const REFUSAL: &str = "refusal";

fn capture<'a>(response: &'a CompletedResponse, receipt: &mut Receipt) -> Vec<&'a OutputItem> {
    let items: Vec<_> = output_items(response.output.as_ref().map(Vec::as_slice)).collect();
    let usage = response.usage.as_ref();
    receipt.capture_usage(usage);
    receipt.input_reported = usage.is_some_and(|usage| usage.input_tokens.0.is_some());
    receipt.search_requests = preset::completed_search_calls(&items);
    let (billing, unknown) =
        preset::billing(response.service_tier.as_str().unwrap_or_default(), &items);
    receipt.billing = billing;
    receipt.additional_cost_unknown = unknown;
    receipt.adopt_model(response.model.as_str().unwrap_or_default());
    items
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
        let Checked::Valid(response) = event.response else {
            return Err(Error::Malformed(Malformed::Completed));
        };
        if event.kind.as_str() != Some(RESPONSE_COMPLETED) || response.has_invalid_shape() {
            return Err(Error::Malformed(Malformed::Completed));
        }
        let items = capture(&response, self.receipt);
        if !response.completed() {
            return Err(Error::Malformed(Malformed::Completed));
        }
        self.refused = items
            .iter()
            .any(|item| item.parts().any(|part| part.kind.as_str() == REFUSAL));
        let selection = select_completion(&items);
        self.suppressed = selection.provided && selection.text.is_empty();
        self.citations = extract(selection.message);
        if selection.text.len() > MAX_TEXT_BYTES {
            return Err(Error::OutputTooLarge);
        }
        self.terminal_text = selection.text;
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
        let text = if self.terminal_text.is_empty() {
            if searched {
                return Err(Error::Malformed(Malformed::MissingSearchOutput));
            }
            if self.suppressed {
                return Err(Error::Output(OutputError::Empty));
            }
            self.text.as_str().trim().to_owned()
        } else if searched {
            strip_tracking_params(&self.terminal_text)
        } else {
            self.terminal_text
        };
        if text.is_empty() || looks_like_tool_call_envelope(&text) {
            return Err(Error::Output(OutputError::Empty));
        }
        Ok(CompletionResult {
            text,
            citations: self.citations,
            ..self.receipt.completion()
        })
    }
}

impl Handler for TextStream<'_> {
    type Packet = CompletedEvent;
    type Error = Error;
    const EVENTS: &'static [&'static str] = &[OUTPUT_TEXT_DELTA, RESPONSE_COMPLETED];

    fn view(packet: &Self::Packet) -> EnvelopeView<'_> {
        EnvelopeView {
            kind: packet.kind.as_str(),
            delta: packet.delta.as_ref(),
            error: packet.error.as_ref(),
        }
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
        capture(&response, self.receipt);
        if response.output.is_absent() {
            self.receipt.additional_cost_unknown = true;
        }
    }
}
