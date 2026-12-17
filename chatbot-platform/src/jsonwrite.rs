use base64ct::{Base64, Encoding};
use serde_json::{Map, Value};

pub fn write_value(out: &mut String, value: &Value) {
    out.push_str(&value.to_string());
}

pub fn write_object(out: &mut String, members: &Map<String, Value>) {
    out.push_str(&serde_json::to_string(members).expect("JSON object serializes"));
}

pub fn write_string(out: &mut String, text: &str) {
    out.push_str(&serde_json::to_string(text).expect("JSON string serializes"));
}

pub struct Object<'a> {
    out: &'a mut String,
    empty: bool,
}

impl<'a> Object<'a> {
    pub fn open(out: &'a mut String) -> Self {
        out.push('{');
        Self { out, empty: true }
    }

    pub fn key(&mut self, name: &str) -> &mut String {
        if !self.empty {
            self.out.push(',');
        }
        self.empty = false;
        write_string(self.out, name);
        self.out.push(':');
        self.out
    }

    pub fn string(&mut self, name: &str, text: &str) {
        write_string(self.key(name), text);
    }

    pub fn base64(&mut self, name: &str, data: &[u8]) {
        let out = self.key(name);
        out.push('"');
        out.push_str(&Base64::encode_string(data));
        out.push('"');
    }

    pub fn value(&mut self, name: &str, value: &Value) {
        write_value(self.key(name), value);
    }

    pub fn raw(&mut self, name: &str, json: &str) {
        self.key(name).push_str(json);
    }

    pub fn close(self) {
        self.out.push('}');
    }
}

pub fn list<T>(
    out: &mut String,
    items: impl IntoIterator<Item = T>,
    mut each: impl FnMut(&mut String, T),
) {
    out.push('[');
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        each(out, item);
    }
    out.push(']');
}
