use serde_json::Value;

use super::super::{
    DependencySnapshot, DependencyStatus, Paging, Principal, Role, RuntimeSummary, Since, Target,
    preview_text, render_session_chat, render_session_chat_fields, render_status_chat,
};
use super::support::{Fake, SessionFault, TOKEN, handler, turn};
use crate::session::{Session, Turn};

pub const GOLDEN: &str = include_str!("../testdata/golden.jsonl");
const MAX_GOLDEN_BYTES: usize = 256 << 10;

pub struct Golden {
    pub fixture: Value,
    pub lines: Vec<Value>,
}

impl Golden {
    pub fn load() -> Self {
        assert!(
            GOLDEN.len() <= MAX_GOLDEN_BYTES,
            "golden file grew to {}",
            GOLDEN.len()
        );
        let mut lines: Vec<Value> = GOLDEN
            .lines()
            .map(|line| serde_json::from_str(line).expect("golden line"))
            .collect();
        let fixture = lines.remove(0);
        assert_eq!(fixture["kind"], "fixture");
        Self { fixture, lines }
    }

    pub fn of(&self, kind: &str) -> impl Iterator<Item = &Value> {
        self.lines.iter().filter(move |line| line["kind"] == kind)
    }

    pub fn turns(list: &Value) -> Vec<Turn> {
        list.as_array()
            .map_or_else(Vec::new, |turns| turns.iter().map(fixture_turn).collect())
    }

    pub fn entries(&self) -> Vec<super::super::audit::Entry> {
        serde_json::from_value(self.fixture["audit"].clone()).expect("audit fixture")
    }
}

fn fixture_turn(value: &Value) -> Turn {
    turn(
        text(&value["role"]),
        text(&value["content"]),
        text(&value["createdAt"]),
    )
}

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

pub fn problem(name: &str) -> &'static str {
    match name {
        "valkey" => "valkey",
        "iris" => "iris",
        "state-db" => "state-db",
        "webhook-inbox" => "webhook-inbox",
        "a" => "a",
        "b" => "b",
        other => panic!("unexpected problem {other}"),
    }
}

pub fn problems(value: &Value) -> Vec<&'static str> {
    value.as_array().map_or_else(Vec::new, |names| {
        names.iter().map(|name| problem(text(name))).collect()
    })
}

fn http_fake(golden: &Golden, case: &Value) -> Fake {
    let deps = &case["deps"];
    let flag = |name: &str| deps.get(name).is_none_or(|value| value == true);
    Fake {
        turns: if case["turns"] == true {
            Golden::turns(&golden.fixture["turns"])
        } else {
            Vec::new()
        },
        entries: if case["audit"] == true {
            golden.entries()
        } else {
            Vec::new()
        },
        session_fault: match text(&case["sessionErr"]) {
            "busy" => SessionFault::Busy,
            "fail" => SessionFault::Failed,
            _ => SessionFault::None,
        },
        append_fails: case["appendErr"] == true,
        list_fails: case["listErr"] == true,
        analytics_fails: case["analyticsErr"] == true,
        snapshot: DependencySnapshot {
            dependencies: DependencyStatus {
                valkey: flag("valkey"),
                state_db: flag("stateDB"),
                iris: flag("iris"),
            },
            problems: problems(&case["problems"]),
        },
        ..Fake::default()
    }
}

fn http_request(case: &Value) -> http::Request<tokio_util::bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(text(&case["method"]))
        .uri(format!("http://bot.local{}", filled(case, "target")));
    match text(&case["token"]) {
        "token" => builder = builder.header("X-Admin-Token", TOKEN),
        "wrong" => builder = builder.header("X-Admin-Token", "nope"),
        _ => {}
    }
    if !text(&case["user"]).is_empty() {
        builder = builder.header("X-Admin-User-Id", text(&case["user"]));
    }
    if let Some(content_type) = case.get("contentType") {
        builder = builder.header("Content-Type", text(content_type));
    }
    builder
        .body(filled(case, "body").into())
        .expect("golden request")
}

fn filled(case: &Value, key: &str) -> String {
    let Some(fill) = case.get(format!("{key}Fill")) else {
        return text(&case[key]).to_owned();
    };
    let count = usize::try_from(fill["count"].as_u64().expect("fill count")).expect("fill count");
    [
        text(&fill["prefix"]),
        &text(&fill["fill"]).repeat(count),
        text(&fill["suffix"]),
    ]
    .concat()
}

fn recorded_rows(recorded: &std::sync::Mutex<super::support::Recorded>) -> Value {
    let recorded = recorded.lock().expect("recorded");
    serde_json::json!({"resets": reset_rows(&recorded.resets), "appended": audit_rows(&recorded.appended)})
}

fn expected_rows(expected: &Value) -> Value {
    let rows = |key: &str| {
        expected
            .get(key)
            .cloned()
            .unwrap_or_else(|| serde_json::json!([]))
    };
    serde_json::json!({"resets": rows("resets"), "appended": rows("appended")})
}

fn audit_rows(events: &[super::super::audit::Event]) -> Value {
    events
        .iter()
        .map(|event| {
            serde_json::json!([
                event.action,
                event.admin_user_id,
                event.room_id,
                event.thread_id,
                event.user_id
            ])
        })
        .collect()
}

fn observed(response: &http::Response<tokio_util::bytes::Bytes>) -> Value {
    let headers: serde_json::Map<String, Value> = [
        ("content-type", "Content-Type"),
        ("cache-control", "Cache-Control"),
        ("retry-after", "Retry-After"),
    ]
    .into_iter()
    .filter_map(|(name, label)| {
        response.headers().get(name).map(|value| {
            (
                label.to_owned(),
                Value::from(value.to_str().expect("ascii header")),
            )
        })
    })
    .collect();
    let body = String::from_utf8(response.body().to_vec()).expect("utf-8 body");
    let uptime = regex::Regex::new(r#""uptimeSeconds":\d+"#).expect("pattern");
    let body = uptime.replace(&body, r#""uptimeSeconds":42"#).into_owned();
    serde_json::json!({"status": response.status().as_u16(), "headers": headers, "body": body})
}

fn reset_rows(resets: &[Target]) -> Value {
    resets
        .iter()
        .map(|target| {
            serde_json::json!([
                target.room_id.as_str(),
                target.thread_id_str(),
                target.user_id.as_str()
            ])
        })
        .collect()
}

#[tokio::test]
async fn http_golden_cases_replay() {
    let golden = Golden::load();
    let mut replayed = 0;
    for case in golden.of("http") {
        let fake = http_fake(&golden, case);
        let recorded = fake.recorded();
        let limit = case["rateLimit"].as_u64().unwrap_or(1000);
        let admin = handler(fake, limit);
        for expected in case["expect"].as_array().expect("expectations") {
            let got = observed(&admin.handle(http_request(case)).await);
            let want = serde_json::json!({"status": expected["status"], "headers": expected["headers"], "body": expected["body"]});
            assert_eq!(got, want, "{}", case["id"]);
            let rows = recorded_rows(&recorded);
            assert_eq!(rows, expected_rows(expected), "{}", case["id"]);
            replayed += 1;
        }
    }
    assert!(replayed > 250, "{replayed}");
}

#[test]
fn preview_golden_cases_replay() {
    let golden = Golden::load();
    for case in golden.of("preview") {
        let max = usize::try_from(case["max"].as_u64().expect("max")).expect("small max");
        let preview = preview_text(text(&case["text"]), max);
        assert_eq!(
            serde_json::json!([preview.text, preview.truncated]),
            case["expect"],
            "{case}"
        );
    }
}

#[test]
fn session_render_golden_cases_replay() {
    let golden = Golden::load();
    let pool = Golden::turns(&golden.fixture["pool"]);
    for case in golden.of("session_render") {
        let turns = case["pool"]
            .as_array()
            .expect("pool")
            .iter()
            .map(|index| {
                pool[usize::try_from(index.as_u64().expect("index")).expect("index")].clone()
            })
            .collect();
        let since = text(&case["since"]);
        let paging = Paging {
            limit: usize::try_from(case["limit"].as_u64().expect("limit")).expect("limit"),
            offset: usize::try_from(case["offset"].as_u64().expect("offset")).expect("offset"),
            since: (!since.is_empty()).then(|| Since::parse(since).expect("since")),
        };
        let room = text(&case["room"]);
        let thread = text(&case["thread"]);
        let user = text(&case["user"]);
        let session = Session {
            summary: String::new(),
            turns,
        };
        let actual = Target::parse(room, thread, user).map_or_else(
            || render_session_chat_fields([room, thread, user], &session, &paging),
            |target| render_session_chat(&target, &session, &paging),
        );
        assert_eq!(actual, text(&case["expect"]), "{case}");
    }
}

#[test]
fn status_render_golden_cases_replay() {
    let golden = Golden::load();
    for case in golden.of("status_render") {
        let principal = Principal {
            user_id: text(&case["user"]).to_owned(),
            role: Role::parse(text(&case["role"])).expect("role"),
        };
        let snapshot = DependencySnapshot {
            dependencies: DependencyStatus {
                valkey: case["valkey"] == true,
                state_db: case["stateDB"] == true,
                iris: case["iris"] == true,
            },
            problems: problems(&case["problems"]),
        };
        let runtime = RuntimeSummary {
            guard_enabled: case["guard"] == true,
            metrics_enabled: case["metrics"] == true,
            transport: text(&case["transport"]).to_owned(),
            ..RuntimeSummary::default()
        };
        assert_eq!(
            render_status_chat(&principal, &snapshot, &runtime),
            text(&case["expect"]),
            "{case}"
        );
    }
}

#[test]
fn intended_differences_carry_reasons() {
    let golden = Golden::load();
    let differences: Vec<&Value> = golden
        .lines
        .iter()
        .filter(|line| line.get("previous").is_some())
        .collect();
    assert_eq!(differences.len(), 17);
    for line in differences {
        assert!(!text(&line["reason"]).is_empty(), "{line}");
    }
}
