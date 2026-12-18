mod golden;
mod migration;
mod store;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_features::types::{ImageDownloadResult, MessageContext};

use super::ImageState;

const JULY_19_0809_KST_NANOS: u64 = 1_784_416_140_123_456_789;
const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn probe_time() -> SystemTime {
    UNIX_EPOCH + Duration::from_nanos(JULY_19_0809_KST_NANOS)
}

fn open_chat_meta() -> MessageContext {
    MessageContext {
        room_id: "18 47*~ä".to_owned(),
        user_id: "user/1+2".to_owned(),
        thread_id: "thr ead".to_owned(),
        observed_thread_id: "thr ead".to_owned(),
        chat_log_id: "9001".to_owned(),
        room_type: "OM".to_owned(),
        thread_scope: 2,
        ..MessageContext::default()
    }
}

fn image_state(prompt: &str, data: Vec<u8>) -> ImageState {
    ImageState {
        prompt: prompt.to_owned(),
        image: ImageDownloadResult {
            data: data.into(),
            mime_type: " image/png ".to_owned(),
        },
        edit_count: 1,
        stored_at: UNIX_EPOCH,
    }
}
