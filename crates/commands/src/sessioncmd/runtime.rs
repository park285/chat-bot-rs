use chatbot_features::types::{Locker, PolicyReplier};

pub trait Runtime: PolicyReplier + Locker {}
