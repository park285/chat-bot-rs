use std::collections::HashMap;

use chatbot_provider::config::{Admin, AdminRole};
use http::header::{HeaderMap, HeaderValue, RETRY_AFTER};
use http::{Response, StatusCode};
use tokio_util::bytes::Bytes;
use zeroize::Zeroizing;

use super::ratelimit::RateLimiter;
use super::response;

pub const HEADER_ADMIN_TOKEN: &str = "X-Admin-Token";
pub const HEADER_ADMIN_USER_ID: &str = "X-Admin-User-Id";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Viewer,
    Operator,
    Admin,
}

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
            Self::Admin => "admin",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().as_str() {
            "viewer" => Some(Self::Viewer),
            "operator" => Some(Self::Operator),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }

    pub fn allows(self, required: Self) -> bool {
        self >= required
    }
}

impl From<AdminRole> for Role {
    fn from(role: AdminRole) -> Self {
        match role {
            AdminRole::Viewer => Self::Viewer,
            AdminRole::Operator => Self::Operator,
            AdminRole::Admin => Self::Admin,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    pub user_id: String,
    pub role: Role,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denial {
    Unauthenticated,
    Forbidden,
    RateLimited,
}

impl Denial {
    pub const fn status(self) -> StatusCode {
        match self {
            Self::Unauthenticated => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        }
    }
}

pub struct Authorizer {
    token: Option<Zeroizing<Vec<u8>>>,
    users: HashMap<String, Role>,
    limiter: Option<RateLimiter>,
}

impl Authorizer {
    pub fn new(
        token: &str,
        users: impl IntoIterator<Item = (String, Role)>,
        limiter: Option<RateLimiter>,
    ) -> Self {
        let token = token.trim();
        Self {
            token: (!token.is_empty()).then(|| Zeroizing::new(token.as_bytes().to_vec())),
            users: users
                .into_iter()
                .filter_map(|(id, role)| {
                    let id = id.trim();
                    (!id.is_empty()).then(|| (id.to_owned(), role))
                })
                .collect(),
            limiter,
        }
    }

    pub fn from_config(admin: &Admin) -> Self {
        let admins = admin.user_ids.iter().map(|id| (id.clone(), Role::Admin));
        let overrides = admin
            .user_roles
            .iter()
            .map(|(id, role)| (id.clone(), Role::from(*role)));
        let limiter = RateLimiter::new(admin.rate_limit, admin.rate_window);
        Self::new(admin.token.expose(), admins.chain(overrides), limiter)
    }

    pub fn authorize(&self, headers: &HeaderMap, minimum: Role) -> Result<Principal, Denial> {
        let Some(token) = &self.token else {
            return Err(Denial::Unauthenticated);
        };
        let presented = headers
            .get(HEADER_ADMIN_TOKEN)
            .map_or(&b""[..], HeaderValue::as_bytes);
        if !httputil::constant_time_eq(presented, token) {
            return Err(Denial::Unauthenticated);
        }
        let user_id = headers
            .get(HEADER_ADMIN_USER_ID)
            .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
            .unwrap_or_default();
        self.admit_user(user_id, minimum, Denial::Unauthenticated)
    }

    pub fn authorize_user(&self, user_id: &str, minimum: Role) -> Result<Principal, Denial> {
        self.admit_user(user_id, minimum, Denial::Forbidden)
    }

    pub fn viewer_user_id(&self) -> Option<&str> {
        self.users
            .iter()
            .filter(|(_, role)| role.allows(Role::Viewer))
            .map(|(id, _)| id.as_str())
            .min()
    }

    pub fn admit(&self, headers: &HeaderMap, minimum: Role) -> Result<Principal, Response<Bytes>> {
        self.authorize(headers, minimum)
            .map_err(|denial| self.denied(denial))
    }

    pub fn denied(&self, denial: Denial) -> Response<Bytes> {
        let status = denial.status();
        let mut denied = response::error(status, status.canonical_reason().unwrap_or_default());
        if denial == Denial::RateLimited {
            let retry_after = self
                .limiter
                .as_ref()
                .map_or(1, RateLimiter::retry_after_seconds);
            denied
                .headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from(retry_after));
        }
        denied
    }

    fn admit_user(
        &self,
        user_id: &str,
        minimum: Role,
        missing: Denial,
    ) -> Result<Principal, Denial> {
        let user_id = user_id.trim();
        let Some(role) = self.users.get(user_id).copied() else {
            return Err(missing);
        };
        if !role.allows(minimum) {
            return Err(Denial::Forbidden);
        }
        if self
            .limiter
            .as_ref()
            .is_some_and(|limiter| !limiter.allow(user_id))
        {
            return Err(Denial::RateLimited);
        }
        Ok(Principal {
            user_id: user_id.to_owned(),
            role,
        })
    }
}
