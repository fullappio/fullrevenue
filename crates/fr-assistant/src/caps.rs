//! FullRevenue AI's rate limits and daily cost caps, as pure arithmetic.
//!
//! Ported from `apps/server/src/services/assistant/limits.ts` (PRD `prd/ai-assistant/PRD.md` §5).
//! The TypeScript keeps the counters in Postgres because they must hold across Workers isolates,
//! Durable Objects and Node restarts. This module deliberately does **not** read or write storage:
//! it takes a snapshot of today's usage, decides, and returns the usage the caller must persist.
//! That keeps the decision testable and lets the Durable Object keep the rows in its own SQLite
//! while the self-host runtime keeps them in its database.
//!
//! Three subjects share one counter row each, per day (UTC):
//!
//! | Subject | Turns | Tokens |
//! |---|---:|---:|
//! | person | 200 | 2,000,000 |
//! | project | 600 | 6,000,000 |
//! | server | 20,000 | 200,000,000 |
//!
//! Plus 20 turns a minute per person, counted by the caller's rate limiter so a refused minute
//! does not consume a daily turn.

use serde::{Deserialize, Serialize};

/// The most a person may ask per minute (the `rate_limits` row, counted by the caller).
pub const DEFAULT_USER_TURNS_PER_MINUTE: u64 = 20;

/// Today's per-person turn budget.
pub const DEFAULT_USER_TURNS_PER_DAY: u64 = 200;

/// Today's per-person token budget (input + output).
pub const DEFAULT_USER_TOKENS_PER_DAY: u64 = 2_000_000;

/// Today's per-project turn budget.
pub const DEFAULT_PROJECT_TURNS_PER_DAY: u64 = 600;

/// Today's per-project token budget.
pub const DEFAULT_PROJECT_TOKENS_PER_DAY: u64 = 6_000_000;

/// Today's per-server turn budget.
pub const DEFAULT_SERVER_TURNS_PER_DAY: u64 = 20_000;

/// Today's per-server token budget.
pub const DEFAULT_SERVER_TOKENS_PER_DAY: u64 = 200_000_000;

/// The eight caps, with the TypeScript defaults.
///
/// Serialized with camelCase keys so `FULLREVENUE_ASSISTANT_CAPS` is the same JSON the TypeScript
/// server reads (`{"userTurnsPerDay": 5}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantCaps {
    pub user_per_minute: u64,
    pub user_turns_per_day: u64,
    pub user_tokens_per_day: u64,
    pub project_turns_per_day: u64,
    pub project_tokens_per_day: u64,
    pub server_turns_per_day: u64,
    pub server_tokens_per_day: u64,
}

impl Default for AssistantCaps {
    fn default() -> Self {
        Self {
            user_per_minute: DEFAULT_USER_TURNS_PER_MINUTE,
            user_turns_per_day: DEFAULT_USER_TURNS_PER_DAY,
            user_tokens_per_day: DEFAULT_USER_TOKENS_PER_DAY,
            project_turns_per_day: DEFAULT_PROJECT_TURNS_PER_DAY,
            project_tokens_per_day: DEFAULT_PROJECT_TOKENS_PER_DAY,
            server_turns_per_day: DEFAULT_SERVER_TURNS_PER_DAY,
            server_tokens_per_day: DEFAULT_SERVER_TOKENS_PER_DAY,
        }
    }
}

/// Parse `FULLREVENUE_ASSISTANT_CAPS`.
///
/// Mirrors `capsFromEnv`: absent or invalid JSON keeps every default; a field is used only when it
/// is a non-negative number, and unknown fields are ignored. A negative or non-numeric field keeps
/// that field's default instead of failing the whole object.
pub fn caps_from_env(raw: Option<&str>) -> AssistantCaps {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return AssistantCaps::default();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return AssistantCaps::default();
    };
    let Some(object) = value.as_object() else {
        return AssistantCaps::default();
    };
    let mut caps = AssistantCaps::default();
    let number = |key: &str| object.get(key).and_then(non_negative_integer);
    if let Some(value) = number("userPerMinute") {
        caps.user_per_minute = value;
    }
    if let Some(value) = number("userTurnsPerDay") {
        caps.user_turns_per_day = value;
    }
    if let Some(value) = number("userTokensPerDay") {
        caps.user_tokens_per_day = value;
    }
    if let Some(value) = number("projectTurnsPerDay") {
        caps.project_turns_per_day = value;
    }
    if let Some(value) = number("projectTokensPerDay") {
        caps.project_tokens_per_day = value;
    }
    if let Some(value) = number("serverTurnsPerDay") {
        caps.server_turns_per_day = value;
    }
    if let Some(value) = number("serverTokensPerDay") {
        caps.server_tokens_per_day = value;
    }
    caps
}

/// A JSON number that can be a cap: non-negative, rounded down like the TypeScript's assignment
/// of a fractional number to an integer column would be by Postgres.
fn non_negative_integer(value: &serde_json::Value) -> Option<u64> {
    if let Some(value) = value.as_u64() {
        return Some(value);
    }
    let float = value.as_f64()?;
    (float >= 0.0 && float.is_finite()).then_some(float as u64)
}

/// The UTC day key the counters are grouped by (`YYYY-MM-DD`), identical to `dayOf` in TypeScript.
pub fn day_of(now: chrono::DateTime<chrono::Utc>) -> String {
    now.format("%Y-%m-%d").to_string()
}

/// Tokens one model step used, as the provider reported them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl TokenUsage {
    pub const ZERO: Self = Self {
        input_tokens: 0,
        output_tokens: 0,
    };

    pub fn new(input_tokens: u64, output_tokens: u64) -> Self {
        Self {
            input_tokens,
            output_tokens,
        }
    }

    /// Input plus output, which is what every token cap counts.
    pub fn total(self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    pub fn is_zero(self) -> bool {
        self.total() == 0
    }

    /// The two directions added, saturating rather than wrapping if a provider reports nonsense.
    pub fn accumulate(&mut self, other: Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
    }
}

/// One subject's usage today: turns taken and tokens spent (input + output).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub turns: u64,
    pub tokens: u64,
}

/// Today's three counter rows, as read before a turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageToday {
    pub user: Usage,
    pub project: Usage,
    pub server: Usage,
}

impl UsageToday {
    /// Adds one step's tokens to the person, the project and the server.
    ///
    /// This is `addUsage` without the database: the caller persists the returned snapshot. The
    /// booleans are the three daily token caps, and the caller stops the running turn when any is
    /// reached (`TurnStatus::OverCap`), exactly like `streamText`'s `stopWhen` in the TypeScript.
    pub fn add_tokens(&mut self, usage: TokenUsage, caps: &AssistantCaps) -> TokenCapReached {
        let tokens = usage.total();
        if tokens == 0 {
            return TokenCapReached::default();
        }
        for subject in [&mut self.user, &mut self.project, &mut self.server] {
            subject.tokens = subject.tokens.saturating_add(tokens);
        }
        self.reached(caps)
    }

    /// Which daily token caps are used up right now.
    pub fn reached(&self, caps: &AssistantCaps) -> TokenCapReached {
        TokenCapReached {
            user: self.user.tokens >= caps.user_tokens_per_day,
            project: self.project.tokens >= caps.project_tokens_per_day,
            server: self.server.tokens >= caps.server_tokens_per_day,
        }
    }
}

/// Whether a daily token cap is used up after a step. Any `true` stops the turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCapReached {
    pub user: bool,
    pub project: bool,
    pub server: bool,
}

impl TokenCapReached {
    pub fn any(self) -> bool {
        self.user || self.project || self.server
    }
}

impl From<TokenCapReached> for bool {
    fn from(value: TokenCapReached) -> Self {
        value.any()
    }
}

/// Why a turn was refused before the model ran. Each variant carries the cap it hit so the message
/// can name the person's own number, as the TypeScript does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CapRefusal {
    /// The per-minute limiter said no (counted by the caller, every attempt).
    PerMinute {
        limit: u64,
    },
    UserTokens {
        limit: u64,
    },
    ProjectTokens {
        limit: u64,
    },
    ServerTokens {
        limit: u64,
    },
    UserTurns {
        limit: u64,
    },
    ProjectTurns {
        limit: u64,
    },
    ServerTurns {
        limit: u64,
    },
}

impl CapRefusal {
    /// The sentence the chat shows, word for word from `limits.ts`, except that the person's
    /// token refusals name the allowance rather than a number: the TypeScript's message is the
    /// same and does not include the token count.
    pub fn message(self) -> String {
        match self {
            Self::PerMinute { limit } => {
                format!("You can ask {limit} questions a minute. Wait a moment and try again.")
            }
            Self::UserTokens { .. } => {
                "You have used today's FullRevenue AI allowance. It resets at midnight UTC."
                    .to_owned()
            }
            Self::ProjectTokens { .. } => {
                "This project has used today's FullRevenue AI allowance. It resets at midnight UTC."
                    .to_owned()
            }
            Self::ServerTokens { .. } => {
                "FullRevenue AI is busy today. Try again tomorrow.".to_owned()
            }
            Self::UserTurns { limit } => format!(
                "You have used today's {limit} questions. The limit resets at midnight UTC."
            ),
            Self::ProjectTurns { .. } => {
                "This project has used today's FullRevenue AI allowance. It resets at midnight UTC."
                    .to_owned()
            }
            Self::ServerTurns { .. } => {
                "FullRevenue AI is busy today. Try again tomorrow.".to_owned()
            }
        }
    }

    /// The row the caller charges the refusal to, for logging and dashboards.
    pub fn subject(self) -> CapSubject {
        match self {
            Self::PerMinute { .. } | Self::UserTokens { .. } | Self::UserTurns { .. } => {
                CapSubject::User
            }
            Self::ProjectTokens { .. } | Self::ProjectTurns { .. } => CapSubject::Project,
            Self::ServerTokens { .. } | Self::ServerTurns { .. } => CapSubject::Server,
        }
    }
}

/// Which counter row a cap or a usage row belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CapSubject {
    User,
    Project,
    Server,
}

/// Whether the caps allow one more turn, without counting it.
///
/// This is the same check [`start_turn`] makes, exposed so the chat pipeline can test it **before**
/// claiming an approval: a refused turn must leave the card pending (nothing ran and nothing was
/// consumed), rather than spend the decision on a turn the model never saw.
pub fn check_start(
    caps: &AssistantCaps,
    usage: UsageToday,
    minute_allowed: bool,
) -> Result<(), CapRefusal> {
    if !minute_allowed {
        return Err(CapRefusal::PerMinute {
            limit: caps.user_per_minute,
        });
    }
    if usage.user.tokens >= caps.user_tokens_per_day {
        return Err(CapRefusal::UserTokens {
            limit: caps.user_tokens_per_day,
        });
    }
    if usage.project.tokens >= caps.project_tokens_per_day {
        return Err(CapRefusal::ProjectTokens {
            limit: caps.project_tokens_per_day,
        });
    }
    if usage.server.tokens >= caps.server_tokens_per_day {
        return Err(CapRefusal::ServerTokens {
            limit: caps.server_tokens_per_day,
        });
    }
    // `start_turn` bumps first and refuses when the bumped count is over; for whole counts that
    // is the same as "already at the cap".
    if usage.user.turns >= caps.user_turns_per_day {
        return Err(CapRefusal::UserTurns {
            limit: caps.user_turns_per_day,
        });
    }
    if usage.project.turns >= caps.project_turns_per_day {
        return Err(CapRefusal::ProjectTurns {
            limit: caps.project_turns_per_day,
        });
    }
    if usage.server.turns >= caps.server_turns_per_day {
        return Err(CapRefusal::ServerTurns {
            limit: caps.server_turns_per_day,
        });
    }
    Ok(())
}

/// Admits or refuses a turn and returns the usage snapshot to persist.
///
/// This is `startTurn` minus the two stores: [`check_start`] decides, then the turn is added to
/// all three counters. `Err` leaves the caller's snapshot untouched, which is the rollback.
pub fn start_turn(
    caps: &AssistantCaps,
    usage: UsageToday,
    minute_allowed: bool,
) -> Result<UsageToday, CapRefusal> {
    check_start(caps, usage, minute_allowed)?;

    let bumped = UsageToday {
        user: Usage {
            turns: usage.user.turns.saturating_add(1),
            tokens: usage.user.tokens,
        },
        project: Usage {
            turns: usage.project.turns.saturating_add(1),
            tokens: usage.project.tokens,
        },
        server: Usage {
            turns: usage.server.turns.saturating_add(1),
            tokens: usage.server.tokens,
        },
    };
    Ok(bumped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: &str) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339(&format!("{day}T12:00:00Z"))
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    #[test]
    fn defaults_match_the_typescript_table() {
        let caps = AssistantCaps::default();
        assert_eq!(caps.user_per_minute, 20);
        assert_eq!(caps.user_turns_per_day, 200);
        assert_eq!(caps.user_tokens_per_day, 2_000_000);
        assert_eq!(caps.project_turns_per_day, 600);
        assert_eq!(caps.project_tokens_per_day, 6_000_000);
        assert_eq!(caps.server_turns_per_day, 20_000);
        assert_eq!(caps.server_tokens_per_day, 200_000_000);
    }

    #[test]
    fn caps_from_env_reads_camel_case_json_and_keeps_defaults_on_bad_input() {
        assert_eq!(caps_from_env(None), AssistantCaps::default());
        assert_eq!(caps_from_env(Some("  ")), AssistantCaps::default());
        assert_eq!(caps_from_env(Some("{oops")), AssistantCaps::default());
        assert_eq!(caps_from_env(Some("[]")), AssistantCaps::default());

        let caps = caps_from_env(Some(r#"{"userTurnsPerDay": 5}"#));
        assert_eq!(
            caps,
            AssistantCaps {
                user_turns_per_day: 5,
                ..AssistantCaps::default()
            }
        );

        // Unknown keys are ignored; negative and non-numeric values keep their default.
        let caps = caps_from_env(Some(
            r#"{"userPerMinute": -2, "projectTokensPerDay": "lots", "serverTurnsPerDay": 12, "surprise": 1}"#,
        ));
        assert_eq!(caps.user_per_minute, DEFAULT_USER_TURNS_PER_MINUTE);
        assert_eq!(caps.project_tokens_per_day, DEFAULT_PROJECT_TOKENS_PER_DAY);
        assert_eq!(caps.server_turns_per_day, 12);

        // A fractional number is used, like the TypeScript's `typeof number` check would store it.
        assert_eq!(
            caps_from_env(Some(r#"{"userTurnsPerDay": 5.9}"#)).user_turns_per_day,
            5
        );
        // Zero is a real cap: it disables the feature without breaking the JSON.
        assert_eq!(
            caps_from_env(Some(r#"{"userTurnsPerDay": 0}"#)).user_turns_per_day,
            0
        );
    }

    #[test]
    fn the_day_is_utc_not_local() {
        assert_eq!(day_of(at("2026-11-30")), "2026-11-30");
        let late = chrono::DateTime::parse_from_rfc3339("2026-11-30T23:59:59.999-05:00")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(day_of(late), "2026-12-01");
    }

    #[test]
    fn a_turn_is_counted_for_all_three_subjects() {
        let caps = AssistantCaps::default();
        let usage = UsageToday::default();
        let after = start_turn(&caps, usage, true).unwrap();
        assert_eq!(after.user.turns, 1);
        assert_eq!(after.project.turns, 1);
        assert_eq!(after.server.turns, 1);
        // The caller's snapshot is untouched until it stores the returned one.
        assert_eq!(usage.user.turns, 0);
    }

    #[test]
    fn the_minute_limit_is_checked_before_the_daily_ones() {
        let caps = AssistantCaps {
            user_tokens_per_day: 0,
            ..AssistantCaps::default()
        };
        let refusal = start_turn(&caps, UsageToday::default(), false).unwrap_err();
        assert_eq!(
            refusal,
            CapRefusal::PerMinute {
                limit: caps.user_per_minute
            }
        );
        assert_eq!(
            refusal.message(),
            "You can ask 20 questions a minute. Wait a moment and try again."
        );
        assert_eq!(refusal.subject(), CapSubject::User);
    }

    #[test]
    fn token_caps_are_checked_in_person_project_server_order() {
        let caps = AssistantCaps {
            user_tokens_per_day: 10,
            project_tokens_per_day: 20,
            server_tokens_per_day: 30,
            ..AssistantCaps::default()
        };
        let usage = UsageToday {
            user: Usage {
                turns: 0,
                tokens: 10,
            },
            project: Usage {
                turns: 0,
                tokens: 20,
            },
            server: Usage {
                turns: 0,
                tokens: 30,
            },
        };
        assert_eq!(
            start_turn(&caps, usage, true),
            Err(CapRefusal::UserTokens { limit: 10 })
        );
        assert_eq!(
            CapRefusal::UserTokens { limit: 10 }.message(),
            "You have used today's FullRevenue AI allowance. It resets at midnight UTC."
        );
        let only_project = UsageToday {
            user: Usage::default(),
            ..usage
        };
        assert_eq!(
            start_turn(&caps, only_project, true),
            Err(CapRefusal::ProjectTokens { limit: 20 })
        );
        let only_server = UsageToday {
            user: Usage::default(),
            project: Usage::default(),
            ..usage
        };
        assert_eq!(
            start_turn(&caps, only_server, true),
            Err(CapRefusal::ServerTokens { limit: 30 })
        );
    }

    #[test]
    fn a_turn_over_the_daily_turn_cap_is_rolled_back() {
        // The user has already used all 3 turns: the fourth is refused and the caller's snapshot
        // is unchanged, which is the rollback the TypeScript does with a -1 bump.
        let caps = AssistantCaps {
            user_turns_per_day: 3,
            ..AssistantCaps::default()
        };
        let usage = UsageToday {
            user: Usage {
                turns: 3,
                tokens: 0,
            },
            project: Usage {
                turns: 3,
                tokens: 0,
            },
            server: Usage {
                turns: 3,
                tokens: 0,
            },
        };
        assert_eq!(
            start_turn(&caps, usage, true),
            Err(CapRefusal::UserTurns { limit: 3 })
        );
        assert_eq!(
            CapRefusal::UserTurns { limit: 3 }.message(),
            "You have used today's 3 questions. The limit resets at midnight UTC."
        );
        // Exactly at the cap is allowed: the comparison is "over", not "at".
        let usage_at_limit = UsageToday {
            user: Usage {
                turns: 2,
                tokens: 0,
            },
            project: Usage {
                turns: 2,
                tokens: 0,
            },
            server: Usage {
                turns: 2,
                tokens: 0,
            },
        };
        assert_eq!(
            start_turn(&caps, usage_at_limit, true).unwrap().user.turns,
            3
        );
    }

    #[test]
    fn project_and_server_turn_caps_refuse_after_the_bump() {
        let caps = AssistantCaps {
            user_turns_per_day: 100,
            project_turns_per_day: 2,
            server_turns_per_day: 100,
            ..AssistantCaps::default()
        };
        let usage = UsageToday {
            project: Usage {
                turns: 2,
                tokens: 0,
            },
            ..UsageToday::default()
        };
        assert_eq!(
            start_turn(&caps, usage, true),
            Err(CapRefusal::ProjectTurns { limit: 2 })
        );
        assert_eq!(
            CapRefusal::ProjectTurns { limit: 2 }.message(),
            "This project has used today's FullRevenue AI allowance. It resets at midnight UTC."
        );
        let caps = AssistantCaps {
            server_turns_per_day: 1,
            ..AssistantCaps::default()
        };
        let usage = UsageToday {
            server: Usage {
                turns: 1,
                tokens: 0,
            },
            ..UsageToday::default()
        };
        assert_eq!(
            start_turn(&caps, usage, true),
            Err(CapRefusal::ServerTurns { limit: 1 })
        );
        assert_eq!(
            CapRefusal::ServerTurns { limit: 1 }.message(),
            "FullRevenue AI is busy today. Try again tomorrow."
        );
    }

    #[test]
    fn tokens_are_added_to_every_subject_and_the_cap_is_reported() {
        let caps = AssistantCaps {
            user_tokens_per_day: 100,
            project_tokens_per_day: 1_000,
            server_tokens_per_day: 1_000,
            ..AssistantCaps::default()
        };
        let mut usage = UsageToday::default();
        let reached = usage.add_tokens(TokenUsage::new(40, 10), &caps);
        assert!(!reached.any());
        assert_eq!(usage.user.tokens, 50);
        assert_eq!(usage.project.tokens, 50);
        assert_eq!(usage.server.tokens, 50);

        let reached = usage.add_tokens(TokenUsage::new(30, 30), &caps);
        assert!(reached.user);
        assert!(!reached.project);
        assert!(!reached.server);
        assert!(reached.any());
        assert_eq!(usage.user.tokens, 110);
        assert_eq!(usage.project.tokens, 110);
        // An empty step does not move any counter.
        let reached = usage.add_tokens(TokenUsage::ZERO, &caps);
        assert!(!reached.any());
        assert_eq!(usage.user.tokens, 110);
    }

    #[test]
    fn token_usage_saturates_instead_of_wrapping() {
        let mut usage = TokenUsage::new(u64::MAX, 5);
        usage.accumulate(TokenUsage::new(5, 5));
        assert_eq!(usage.input_tokens, u64::MAX);
        assert_eq!(usage.output_tokens, 10);
        assert_eq!(usage.total(), u64::MAX);
    }
}
