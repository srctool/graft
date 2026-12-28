// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Hosting services for Graft (Provider Model, ADR-4). The rest of Graft speaks in the neutral words of
//! [`model`]: change request, review, check, issue. Only [`github`] says "GitHub": it maps GitHub's JSON to
//! those types. Nothing here reaches the network: [`http::HttpClient`] is what a caller supplies (the sidecar
//! sends it through Croft's `http.request`), so tests run on recorded responses.

pub mod error;
pub mod github;
pub mod github_client;
pub mod http;
pub mod model;
pub mod pipelines;
pub mod projects;
pub mod remote;

/// A fake HTTP client that serves recorded responses.
#[cfg(feature = "testing")]
pub mod testing;
