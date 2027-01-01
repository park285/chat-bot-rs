use chatbot_provider::ai::attempt::Probe;
use chatbot_provider::ai::exchange::{EventStream, StreamError};
use llm::anthropic::{AccumulateError, Error, decode_event, text_of};

use super::response;
use chatbot_provider::ai::exchange::Meter;
use llm::anthropic::Message;

pub struct Progress {
    pub(super) meter: Meter,
    pub(super) message: Message,
}

impl Progress {
    pub(super) fn record(&mut self) {
        let searches = self.message.usage.web_search_requests;
        self.meter.observe(|observation| {
            observation.search_requests = searches;
            observation.additional_cost_unknown = searches > 0;
        });
        self.meter
            .set_usage(response::analytics_usage(&self.message.usage));
    }
}

#[derive(Debug)]
pub enum StreamFailure {
    Stream(StreamError),
    Event,
    ErrorEvent(Vec<u8>),
    Accumulate(AccumulateError),
}

pub async fn read(
    events: &mut EventStream,
    progress: &mut Progress,
    probe: &Probe,
) -> Result<(), StreamFailure> {
    while let Some(event) = events.next().await.map_err(StreamFailure::Stream)? {
        let mut event = match decode_event(&event) {
            Ok(Some(decoded)) => decoded,
            Ok(None) => continue,
            Err(Error::Provider) => return Err(StreamFailure::ErrorEvent(event.data)),
            Err(_) => return Err(StreamFailure::Event),
        };
        if text_of(&event, "type") == "message_start" {
            probe.first_event();
        }
        progress
            .message
            .accumulate(&mut event)
            .map_err(StreamFailure::Accumulate)?;
        progress.record();
    }
    Ok(())
}
