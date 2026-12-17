use std::process::ExitCode;
use std::time::Duration;

use chatbot_features::media::ImageDownloader;
use chatbot_features::profile::MediaDownloader;
use chatbot_platform::errorchain::Chain;
use envutil::Env;
use iris_client::{BaseUrlDialGuard, Client, DialGuardOptions, MemberListResponse, TransportKind};

use crate::flags::{self, Flag, Nanos, Options};

#[cfg(test)]
mod tests;

const MAX_TIMEOUT_SECONDS: i64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileCase {
    pub room_id: i64,
    pub user_id: i64,
}

pub fn parse_case(raw: &str) -> Result<ProfileCase, String> {
    let parts: Vec<&str> = raw.trim().split(':').collect();
    let [room, user] = parts.as_slice() else {
        return Err("want roomID:userID".to_owned());
    };
    let positive = |text: &str| text.trim().parse::<i64>().ok().filter(|id| *id > 0);
    let room_id = positive(room).ok_or_else(|| "invalid roomID".to_owned())?;
    let user_id = positive(user).ok_or_else(|| "invalid userID".to_owned())?;
    Ok(ProfileCase { room_id, user_id })
}

struct SmokeOptions {
    cases: Vec<ProfileCase>,
    timeout: Nanos,
}

impl Default for SmokeOptions {
    fn default() -> Self {
        Self {
            cases: Vec::new(),
            timeout: Nanos(20_000_000_000),
        }
    }
}

impl Options for SmokeOptions {
    const NAME: &'static str = "iris-profile-media-smoke";
    const FLAGS: &'static [Flag] = &[
        Flag {
            name: "case",
            kind: "value",
            default: "",
            usage: "profile case in roomID:userID form; repeatable",
        },
        Flag {
            name: "timeout",
            kind: "duration",
            default: "20s",
            usage: "per-case timeout",
        },
    ];

    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        if name == "case" {
            self.cases.push(parse_case(value)?);
        } else {
            self.timeout = flags::duration(value)?;
        }
        Ok(())
    }
}

pub fn main(args: &[String]) -> ExitCode {
    let options = match crate::parse_flags::<SmokeOptions>(args) {
        Ok((options, _)) => options,
        Err(code) => return code,
    };
    let outcome = crate::block_on(run(options))
        .map_err(|error| format!("start runtime: {error}", error = Chain(&error)));
    crate::finish(outcome.and_then(|outcome| outcome))
}

async fn run(options: SmokeOptions) -> Result<(), String> {
    if options.cases.is_empty() {
        return Err("at least one -case roomID:userID is required".to_owned());
    }
    let timeout = options
        .timeout
        .positive()
        .ok_or_else(|| "-timeout must be positive".to_owned())?;
    let client = iris_client(&Env::from_process()).await?;
    let downloader = ImageDownloader::new()
        .map_err(|error| format!("create media downloader: {error}", error = Chain(&error)))?;
    let mut outcome = Ok(());
    for (index, case) in options.cases.iter().enumerate() {
        let number = index + 1;
        let checked = tokio::time::timeout(timeout, run_case(&client, &downloader, *case, number))
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "timed out after {}",
                    chatbot_platform::duration::format(timeout)
                ))
            });
        if let Err(error) = checked {
            outcome = Err(format!("case={number}: {error}"));
            break;
        }
    }
    client.close().await;
    outcome
}

async fn iris_client(env: &Env) -> Result<Client, String> {
    let load =
        |error: envutil::Error| format!("load Iris client config: {error}", error = Chain(&error));
    let text = |key: &str, default: &str| {
        env.parse::<String>(key)
            .map(|value| value.unwrap_or_else(|| default.to_owned()))
            .map_err(load)
    };
    let base_url = text("IRIS_BASE_URL", "")?;
    let transport = text("IRIS_TRANSPORT", "h3")?;
    let ca_file = text("IRIS_H3_CA_FILE", "")?;
    let server_name = text("IRIS_H3_SERVER_NAME", "")?;
    let bot_token = env
        .secret("IRIS_BOT_TOKEN")
        .map(|secret| secret.map_or_default(|secret| secret.expose().to_owned()))
        .map_err(|error| {
            format!(
                "load Iris client config: load IRIS_BOT_TOKEN: {error}",
                error = Chain(&error)
            )
        })?;
    let timeout = timeout_seconds(env)?;
    let transport = TransportKind::parse(&transport)
        .map_err(|error| format!("load Iris client config: {error}", error = Chain(&error)))?;
    let mut builder = Client::builder()
        .base_url(base_url.trim())
        .bot_token(bot_token.trim())
        .transport(transport)
        .h3_ca_cert_file(&ca_file)
        .h3_server_name(&server_name)
        .timeout(timeout);
    if !base_url.trim().is_empty() && transport != TransportKind::Http1 {
        let guard = BaseUrlDialGuard::new(&base_url, DialGuardOptions::default())
            .await
            .map_err(|error| {
                format!(
                    "build Iris client options: build Iris H3 dial guard option: {error}",
                    error = Chain(&error)
                )
            })?;
        builder = builder.h3_dial_guard(guard);
    }
    builder
        .build()
        .map_err(|error| format!("create Iris client: {error}", error = Chain(&error)))
}

fn timeout_seconds(env: &Env) -> Result<Duration, String> {
    let fail =
        |cause: String| format!("load Iris client config: load IRIS_HTTP_TIMEOUT_SECONDS: {cause}");
    let Some(seconds) = env
        .parse::<i64>("IRIS_HTTP_TIMEOUT_SECONDS")
        .map_err(|error| fail(Chain(&error).to_string()))?
    else {
        return Ok(Duration::from_secs(10));
    };
    match u64::try_from(seconds) {
        Ok(seconds) if seconds > 0 && seconds.cast_signed() <= MAX_TIMEOUT_SECONDS => {
            Ok(Duration::from_secs(seconds))
        }
        _ => Err(fail(format!(
            "must be between 1 and {MAX_TIMEOUT_SECONDS} seconds, got {seconds}"
        ))),
    }
}

async fn run_case(
    client: &Client,
    downloader: &ImageDownloader,
    case: ProfileCase,
    number: usize,
) -> Result<(), String> {
    let members = client
        .get_members_with_profile_refresh(case.room_id, case.user_id)
        .await
        .map_err(|error| {
            format!(
                "get members with profile refresh: {error}",
                error = Chain(&error)
            )
        })?;
    let profile_url =
        profile_url(&members, case.user_id).ok_or_else(|| "target member not found".to_owned())?;
    if profile_url.is_empty() {
        return Err("profile image url not found".to_owned());
    }
    let parsed =
        url::Url::parse(&profile_url).map_err(|_| "invalid profile media url".to_owned())?;
    let download = downloader
        .download_profile_media(&profile_url)
        .await
        .map_err(|error| format!("download profile media: {error}", error = Chain(&error)))?;
    crate::print_line(&format!(
        "case={number} members={} has_query={} size={} mime={} signature={}",
        members.members.len(),
        parsed.query().is_some_and(|query| !query.trim().is_empty()),
        download.data.len(),
        download.mime_type,
        signature(&download.data),
    ))
}

pub fn profile_url(members: &MemberListResponse, user_id: i64) -> Option<String> {
    members
        .members
        .iter()
        .find(|member| member.user_id == user_id)
        .map(|member| {
            member
                .profile_image_url
                .as_deref()
                .map_or_else(String::new, |url| url.trim().to_owned())
        })
}

pub const fn signature(data: &[u8]) -> &'static str {
    match data {
        [0xFF, 0xD8, 0xFF, ..] => "jpeg",
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n', ..] => "png",
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => "gif",
        [_, _, _, _, b'f', b't', b'y', b'p', _, _, _, _, ..] => "mp4",
        _ => "unknown",
    }
}
