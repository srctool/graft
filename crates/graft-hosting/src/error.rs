// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! What can go wrong in a request to a host, in words that never hold a token, a header or a URL.

use crate::github::MapError;
use crate::http::HttpError;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HostError {
    /// No account, or the host refused the token (401).
    #[error("not signed in")]
    SignedOut,
    /// The allowance is used up (403 or 429 with nothing left, or a rate-limit error in GraphQL). `resets_at`
    /// is when it renews, in seconds since 1970, when the host said.
    #[error("the rate limit is used up")]
    RateLimited { resets_at: Option<u64> },
    /// The account may not see it: the organisation wants the token authorised for SSO, or the token lacks
    /// a scope (403).
    #[error("the host refused access")]
    Forbidden { sso: bool },
    /// No such repository, pull request or file, or none the account can see (404).
    #[error("not found")]
    NotFound,
    /// The file is not text.
    #[error("not text")]
    NotText,
    /// The file is larger than Graft shows.
    #[error("too large")]
    TooLarge,
    /// No answer: offline, a timeout, TLS.
    #[error("the host could not be reached")]
    Network,
    /// Croft did not allow the request.
    #[error("the request was not allowed")]
    Denied,
    #[error("cancelled")]
    Cancelled,
    /// A 5xx, or a status nobody expected.
    #[error("the host answered with status {0}")]
    Status(u16),
    /// An answer that is not the shape the host documents.
    #[error("the host's answer was not understood")]
    Unexpected,
}

impl HostError {
    /// Graft's code for the error, as it appears in `error.data.code` (Architecture, ADR-23).
    pub fn code(&self) -> &'static str {
        match self {
            Self::SignedOut => "GRAFT-S-HOSTING-SIGNEDOUT",
            Self::RateLimited { .. } => "GRAFT-S-HOSTING-RATELIMIT",
            Self::Forbidden { .. } => "GRAFT-S-HOSTING-FORBIDDEN",
            Self::NotFound => "GRAFT-S-HOSTING-NOTFOUND",
            Self::NotText => "GRAFT-S-HOSTING-NOTTEXT",
            Self::TooLarge => "GRAFT-S-HOSTING-TOOLARGE",
            Self::Network => "GRAFT-S-HOSTING-NETWORK",
            Self::Denied => "GRAFT-S-HOSTING-DENIED",
            Self::Cancelled => "GRAFT-S-HOSTING-CANCELLED",
            Self::Status(_) | Self::Unexpected => "GRAFT-S-HOSTING-GITHUB",
        }
    }

    /// A sentence for the screen: what happened and what to do.
    pub fn message(&self) -> String {
        match self {
            Self::SignedOut => "Sign in to GitHub to see this.".to_owned(),
            Self::RateLimited { .. } => {
                "GitHub's request limit is used up for now. It renews soon.".to_owned()
            }
            Self::Forbidden { sso: true } => {
                "Your organisation requires the token to be authorised for single sign-on. Authorise it on GitHub, then try again.".to_owned()
            }
            Self::Forbidden { sso: false } => {
                "GitHub does not let this account see that. The token may lack a permission.".to_owned()
            }
            Self::NotFound => "GitHub has no such repository, pull request or file, or this account cannot see it.".to_owned(),
            Self::NotText => "That file is not text.".to_owned(),
            Self::TooLarge => "That file is too large to show.".to_owned(),
            Self::Network => "Could not reach GitHub. Check the connection and try again.".to_owned(),
            Self::Denied => "Croft did not allow Graft to reach api.github.com.".to_owned(),
            Self::Cancelled => "Cancelled.".to_owned(),
            Self::Status(status) => format!("GitHub answered with status {status}."),
            Self::Unexpected => "GitHub answered with something Graft did not understand.".to_owned(),
        }
    }
}

impl From<HttpError> for HostError {
    fn from(error: HttpError) -> Self {
        match error {
            HttpError::Network(_) => Self::Network,
            HttpError::Denied(_) => Self::Denied,
            HttpError::Cancelled => Self::Cancelled,
        }
    }
}

impl From<MapError> for HostError {
    fn from(_: MapError) -> Self {
        Self::Unexpected
    }
}
