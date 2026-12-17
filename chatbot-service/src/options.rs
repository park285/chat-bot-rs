#[cfg(test)]
mod tests;

use std::fmt;
use std::time::Duration;

use chatbot_commands::answer;
use chatbot_commands::sessioncmd::Limits;
use chatbot_features::draw;
use chatbot_platform::workerbudget::{BudgetError, validate_ask_timeout, validate_image_timeout};
use chatbot_provider::config::{Command, Draw, Pool};

use super::lane::{LaneSettings, SettingsError};
use super::userlock::USER_LOCK_SLACK;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub command: Command,
    pub summary: Pool,
    pub draw: Draw,
    pub answer: answer::Settings,
    pub image_vision_timeout: Duration,
    pub sessions: Limits,
    pub lookup_timeout: Duration,
    pub mention_inbox: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attached {
    pub mention_repository: bool,
    pub grounder: bool,
    pub draw: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionsError {
    SessionLimits,
    NotPositive(&'static str),
    AskBudget(BudgetError),
    ImageBudget(BudgetError),
    Lane(&'static str, SettingsError),
    ResponseSchemaRequired,
    MentionInboxRepositoryRequired,
    DrawPartsRequired,
}

impl fmt::Display for OptionsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SessionLimits => formatter.write_str(
                "validate session limits: session max count, list size and pinned must be positive",
            ),
            Self::NotPositive(name) => {
                write!(formatter, "validate worker options: {name} must be positive")
            }
            Self::AskBudget(_) => formatter.write_str("validate command ask timeout budget"),
            Self::ImageBudget(_) => formatter.write_str("validate command image timeout budget"),
            Self::Lane(lane, _) => write!(
                formatter,
                "create {lane} worker pool: create {} managed pool",
                pool_label(lane)
            ),
            Self::ResponseSchemaRequired => {
                formatter.write_str("structured output schema is required")
            }
            Self::MentionInboxRepositoryRequired => formatter.write_str(
                "validate mention inbox options: mention inbox repository is required when mention inbox is enabled",
            ),
            Self::DrawPartsRequired => formatter.write_str(
                "validate draw options: image creator, state store and quota are required when draw is enabled",
            ),
        }
    }
}

impl std::error::Error for OptionsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::AskBudget(error) | Self::ImageBudget(error) => Some(error),
            Self::Lane(_, error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lanes {
    pub command: LaneSettings,
    pub summary: LaneSettings,
    pub draw: Option<LaneSettings>,
}

impl Options {
    pub fn validate(&self, attached: Attached) -> Result<Lanes, OptionsError> {
        if let Some((name, _)) = self
            .durations(attached.grounder)
            .into_iter()
            .find(|(_, value)| value.is_zero())
        {
            return Err(OptionsError::NotPositive(name));
        }
        let Limits {
            max_count,
            max_list,
            max_pinned,
        } = self.sessions;
        if max_count == 0 || max_list == 0 || max_pinned == 0 {
            return Err(OptionsError::SessionLimits);
        }
        self.budgets(attached.grounder)?;
        if self.mention_inbox && !attached.mention_repository {
            return Err(OptionsError::MentionInboxRepositoryRequired);
        }
        if self.draw.enabled && !attached.draw {
            return Err(OptionsError::DrawPartsRequired);
        }
        if self.answer.response_schema.is_empty() {
            return Err(OptionsError::ResponseSchemaRequired);
        }
        self.lanes()
    }

    fn durations(&self, grounder: bool) -> Vec<(&'static str, Duration)> {
        let answer = &self.answer;
        let mut durations = vec![
            ("generation timeout", answer.generation_timeout),
            ("stream notify first delay", answer.first_notice_delay),
            ("stream notify second delay", answer.second_notice_delay),
            ("image vision timeout", self.image_vision_timeout),
            ("image vision min budget", answer.image_vision_min_budget),
            ("session append timeout", answer.append_timeout),
            ("question status lookup timeout", self.lookup_timeout),
            ("command max queue age", self.command.max_queue_age),
            ("command cleanup timeout", self.command.cleanup_timeout),
            ("command stock timeout", self.command.stock_timeout),
            ("summary job timeout", self.summary.attempt_timeout),
            ("summary max queue age", self.summary.max_queue_age),
            ("summary cleanup timeout", self.summary.cleanup_timeout),
        ];
        if grounder {
            durations.push(("web search grounding timeout", answer.grounding_timeout));
        }
        if self.draw.enabled {
            durations.extend([
                ("draw job timeout", self.draw.pool.attempt_timeout),
                ("draw max queue age", self.draw.pool.max_queue_age),
                ("draw cleanup timeout", self.draw.pool.cleanup_timeout),
            ]);
        }
        durations
    }

    fn budgets(&self, grounder: bool) -> Result<(), OptionsError> {
        validate_ask_timeout(
            self.command.ask_timeout,
            self.answer.generation_timeout,
            self.command.cleanup_timeout,
            if grounder {
                self.answer.grounding_timeout
            } else {
                Duration::ZERO
            },
        )
        .map_err(OptionsError::AskBudget)?;
        validate_image_timeout(self.command.image_timeout, self.image_vision_timeout)
            .map_err(OptionsError::ImageBudget)
    }

    fn lanes(&self) -> Result<Lanes, OptionsError> {
        let command = LaneSettings {
            workers: self.command.workers,
            queue_capacity: self.command.queue_capacity,
            cleanup_timeout: self.command.cleanup_timeout,
            finalize_concurrency: self.command.finalize_concurrency,
            finalize_capacity: self.command.finalize_capacity,
        };
        command
            .validate()
            .map_err(|error| OptionsError::Lane("command", error))?;
        let draw = self
            .draw
            .enabled
            .then(|| pool_lane(&self.draw.pool))
            .map(|lane| lane.validate().map(|()| lane))
            .transpose()
            .map_err(|error| OptionsError::Lane("draw", error))?;
        let summary = pool_lane(&self.summary);
        summary
            .validate()
            .map_err(|error| OptionsError::Lane("summary", error))?;
        Ok(Lanes {
            command,
            summary,
            draw,
        })
    }

    pub fn command_lock_timeout(&self, job_timeout: Duration) -> Duration {
        self.command
            .max_queue_age
            .saturating_add(job_timeout)
            .saturating_add(super::lane::finalization_budget(
                self.command.cleanup_timeout,
                self.command.finalize_capacity,
                self.command.finalize_concurrency,
            ))
            .saturating_add(USER_LOCK_SLACK)
    }

    pub fn ask_lock_timeout(&self) -> Duration {
        self.command_lock_timeout(self.command.ask_timeout)
    }

    pub fn image_lock_timeout(&self) -> Duration {
        self.command_lock_timeout(self.command.image_timeout)
    }

    pub fn summary_lock_timeout(&self) -> Duration {
        self.summary
            .max_queue_age
            .saturating_add(self.summary.attempt_timeout)
            .saturating_add(super::lane::finalization_budget(
                self.summary.cleanup_timeout,
                self.summary.finalize_capacity,
                self.summary.finalize_concurrency,
            ))
            .saturating_add(USER_LOCK_SLACK)
    }

    pub fn draw_settings(&self, exempt: Exempt) -> draw::Settings {
        let pool = &self.draw.pool;
        draw::Settings {
            job_timeout: pool.attempt_timeout,
            max_queue_age: pool.max_queue_age,
            quota_lease: pool
                .max_queue_age
                .saturating_add(pool.attempt_timeout)
                .saturating_add(super::lane::finalization_budget(
                    pool.cleanup_timeout,
                    pool.finalize_capacity,
                    pool.finalize_concurrency,
                ))
                .saturating_add(USER_LOCK_SLACK),
            ask_lock_timeout: self.ask_lock_timeout(),
            image_lock_timeout: self.image_lock_timeout(),
            primary_timeout: self.draw.primary_timeout,
            cleanup_reserve: self.draw.cleanup_reserve,
            exempt_rooms: exempt.rooms,
            exempt_users: exempt.users,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exempt {
    pub rooms: std::collections::HashSet<String>,
    pub users: std::collections::HashSet<String>,
}

const fn pool_lane(pool: &Pool) -> LaneSettings {
    LaneSettings {
        workers: pool.workers,
        queue_capacity: pool.queue_capacity,
        cleanup_timeout: pool.cleanup_timeout,
        finalize_concurrency: pool.finalize_concurrency,
        finalize_capacity: pool.finalize_capacity,
    }
}

fn pool_label(lane: &str) -> &str {
    if lane == "summary" {
        "chat summary"
    } else {
        lane
    }
}
