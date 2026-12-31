use chatbot_provider::ai::attempt::Probe;
use chatbot_provider::ai::exchange::{EventStream, StreamError};
use llm::anthropic::{AccumulateError, Error, decode_event, text_of};

use super::Progress;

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
