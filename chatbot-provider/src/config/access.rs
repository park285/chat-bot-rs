use std::collections::BTreeMap;
use std::time::Duration;

use super::reader::Reader;
use super::shared::MIN_TOKEN_BYTES;
use super::{Secret, at_least_one, non_zero};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminRole {
    Viewer,
    Operator,
    Admin,
}

impl AdminRole {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().as_str() {
            "viewer" => Some(Self::Viewer),
            "operator" => Some(Self::Operator),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admin {
    pub enabled: bool,
    pub token: Secret,
    pub user_ids: Vec<String>,
    pub user_roles: BTreeMap<String, AdminRole>,
    pub room_ids: Vec<String>,
    pub rate_limit: u64,
    pub rate_window: Duration,
    pub audit_max_entries: u64,
    pub audit_retention: Duration,
}

impl Admin {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        let enabled = reader.flag("ADMIN_ENABLED", false);
        let rate_limit = reader.count("ADMIN_RATE_LIMIT", 60);
        let rate_window = reader.duration("ADMIN_RATE_WINDOW", Duration::from_mins(1));
        let audit_max_entries = reader.count("ADMIN_AUDIT_MAX_ENTRIES", 500);
        let audit_retention = reader.duration("ADMIN_AUDIT_RETENTION", Duration::from_hours(720));
        let token = reader.file_only_secret("ADMIN_TOKEN");
        let user_ids = reader.list("ADMIN_USER_IDS");
        let raw_roles = reader.map("ADMIN_USER_ROLES");
        let user_roles = roles(reader, &user_ids, raw_roles);
        Self {
            enabled,
            token,
            user_ids,
            user_roles,
            room_ids: reader.list("ADMIN_ROOM_IDS"),
            rate_limit,
            rate_window,
            audit_max_entries,
            audit_retention,
        }
    }

    pub(super) fn problems(&self) -> Vec<String> {
        let mut problems = self.requirement_problems();
        problems.extend(at_least_one(&[("ADMIN_RATE_LIMIT", self.rate_limit)]));
        problems.extend(non_zero(&[("ADMIN_RATE_WINDOW", self.rate_window)]));
        problems.extend(at_least_one(&[(
            "ADMIN_AUDIT_MAX_ENTRIES",
            self.audit_max_entries,
        )]));
        problems.extend(non_zero(&[("ADMIN_AUDIT_RETENTION", self.audit_retention)]));
        problems
    }

    fn requirement_problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if !self.enabled {
            return problems;
        }
        let token_bytes = self.token.expose().trim().len();
        if token_bytes == 0 {
            problems.push("ADMIN_TOKEN is required when ADMIN_ENABLED is true".to_owned());
        } else if token_bytes < MIN_TOKEN_BYTES {
            problems.push(
                "ADMIN_TOKEN must contain at least 32 bytes when ADMIN_ENABLED is true".to_owned(),
            );
        }
        if self.user_ids.is_empty() {
            problems.push("ADMIN_USER_IDS is required when ADMIN_ENABLED is true".to_owned());
        }
        problems
    }
}

fn roles(
    reader: &mut Reader<'_>,
    user_ids: &[String],
    raw: BTreeMap<String, String>,
) -> BTreeMap<String, AdminRole> {
    let (mut invalid, mut unknown) = (0, 0);
    let mut roles = BTreeMap::new();
    for (user_id, raw_role) in raw {
        match AdminRole::parse(&raw_role) {
            None => invalid += 1,
            Some(_) if !user_ids.contains(&user_id) => unknown += 1,
            Some(role) => {
                roles.insert(user_id, role);
            }
        }
    }
    if invalid > 0 {
        reader.problem(format!(
            "ADMIN_USER_ROLES: {} with a role outside viewer, operator, admin",
            count_entries(invalid)
        ));
    }
    if unknown > 0 {
        reader.problem(format!(
            "ADMIN_USER_ROLES: {} with a userId absent from ADMIN_USER_IDS",
            count_entries(unknown)
        ));
    }
    roles
}

fn count_entries(count: usize) -> String {
    if count == 1 {
        "1 entry".to_owned()
    } else {
        format!("{count} entries")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Access {
    pub banned_user_ids: Vec<String>,
    pub banned_room_ids: Vec<String>,
    pub designated_user_names: BTreeMap<String, String>,
    pub nickname_history_display_limits: BTreeMap<String, usize>,
}

impl Access {
    pub(super) fn read(reader: &mut Reader<'_>) -> Self {
        Self {
            banned_user_ids: reader.list("BANNED_USER_IDS"),
            banned_room_ids: reader.list("BANNED_ROOM_IDS"),
            designated_user_names: designated_names(reader),
            nickname_history_display_limits: nickname_limits(reader),
        }
    }
}

fn room_scoped(key: &str) -> bool {
    key.trim()
        .split_once('/')
        .is_some_and(|(room, user)| !room.trim().is_empty() && !user.trim().is_empty())
}

fn designated_names(reader: &mut Reader<'_>) -> BTreeMap<String, String> {
    const KEY: &str = "DESIGNATED_USER_NAMES";
    let names = reader.map(KEY);
    let invalid = names.keys().filter(|key| !room_scoped(key)).count();
    if invalid == 0 {
        return names;
    }
    reader.fail(
        KEY,
        format!(
            "{invalid} of {} entries are not roomID/userID keys",
            names.len()
        ),
    );
    BTreeMap::new()
}

fn nickname_limits(reader: &mut Reader<'_>) -> BTreeMap<String, usize> {
    const KEY: &str = "NICKNAME_HISTORY_DISPLAY_LIMITS";
    let entries = reader.ordered_map(KEY);
    let total = entries.len();
    if let Some(index) = entries.iter().position(|(key, _)| !room_scoped(key)) {
        reader.fail(
            KEY,
            format!("entry #{} of {total}: key is not roomID/userID", index + 1),
        );
        return BTreeMap::new();
    }
    let mut limits = BTreeMap::new();
    for (index, (key, value)) in entries.into_iter().enumerate() {
        let Some(limit) = value
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|limit| *limit > 0)
        else {
            reader.fail(
                KEY,
                format!(
                    "entry #{} of {total}: value is not a positive integer",
                    index + 1
                ),
            );
            return BTreeMap::new();
        };
        limits.insert(key, limit);
    }
    limits
}
