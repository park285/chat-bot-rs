use llm::sse::named::Event;

use super::TextStream;
use crate::error::Error;
use crate::meter::Receipt;
use chatbot_provider::ai::llm::OutputError;
use llm::openai::stream::Order;

fn event(data: String) -> Event {
    Event {
        event_type: Vec::new(),
        data: data.into_bytes(),
    }
}

fn finish(output: &str) -> String {
    let fields = if output.is_empty() {
        String::new()
    } else {
        format!(r#","output":{output}"#)
    };
    let mut receipt = Receipt::new("model");
    let mut stream = TextStream::new(&mut receipt);
    let mut order = Order::default();
    let events = [
        r#"{"type":"response.output_text.delta","delta":"delta"}"#.to_owned(),
        format!(r#"{{"type":"response.completed","response":{{"status":"completed"{fields}}}}}"#),
    ];
    for data in events {
        if let Err(error) = order.dispatch(&event(data), &mut stream) {
            return format!("dispatch {error:?}");
        }
    }
    match stream.finish(order.terminal()) {
        Ok(result) => result.text,
        Err(Error::Output(OutputError::Empty)) => "rejected".to_owned(),
        Err(error) => format!("error {error:?}"),
    }
}

#[test]
fn terminal_message_evidence_controls_delta_fallback() {
    for (output, expected) in [
        ("", "delta"),
        (
            r#"[{"type":"message","status":"incomplete","content":[{"type":"output_text","text":""}]}]"#,
            "rejected",
        ),
        (
            r#"[{"type":"message","status":"incomplete","content":[{"type":"output_text","text":"partial"}]}]"#,
            "rejected",
        ),
        (
            r#"[{"type":"message","status":"failed","content":[{"type":"output_text","text":"partial"}]}]"#,
            "rejected",
        ),
        (
            r#"[{"type":"message","status":"completed","content":[{"type":"output_text","text":"{\"tool_calls\":[]}"}]}]"#,
            "rejected",
        ),
        (
            r#"[{"type":"message","content":[{"type":"output_text","text":"canonical"}]}]"#,
            "canonical",
        ),
        (
            r#"[{"type":"message","content":[{"type":"output_text","text":"{\"to"}]},{"type":"message","content":[{"type":"output_text","text":"ol_calls\":[]}"}]}]"#,
            "rejected",
        ),
        (
            r#"[{"type":"message","content":[{"type":"output_text","text":"  앞 "}]},{"type":"message","content":[{"type":"output_text","text":" 뒤  "}]}]"#,
            "앞  뒤",
        ),
        (
            r#"[{"type":"message","content":[{"type":"output_text","text":"draft"}]},{"type":"message","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":"fi"},{"type":"output_text","text":"nal"}]}]"#,
            "final",
        ),
        (
            r#"[{"type":"image_generation_call","status":"completed","result":"aGVsbG8="}]"#,
            "delta",
        ),
        (
            r#"[{"type":"message","status":"incomplete","content":[{"type":"output_text","text":"partial"}]},{"type":"message","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":"terminal-final"}]}]"#,
            "terminal-final",
        ),
    ] {
        assert_eq!(finish(output), expected, "{output}");
    }
}
