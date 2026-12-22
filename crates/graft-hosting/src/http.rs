// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! What the hosting code needs from the network, as a trait. Graft's sidecar has no network of its own: it
//! asks Croft (`http.request`), which checks the sprout's `permissions.network` hosts. A caller supplies the
//! implementation; tests supply a fake that serves recorded responses.

use std::future::Future;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn get(url: &str) -> Self {
        Self {
            method: "GET".to_owned(),
            url: url.to_owned(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn post_json(url: &str, body: &serde_json::Value) -> Self {
        Self {
            method: "POST".to_owned(),
            url: url.to_owned(),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: Some(body.to_string().into_bytes()),
        }
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// A header by name, ignoring case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::from_slice(&self.body)
    }
}

/// Why no response came. An answer with an error status is a response, not an `HttpError`.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    /// No connection, a timeout, a TLS failure.
    #[error("the network request failed: {0}")]
    Network(String),
    /// Croft did not allow it: the host is not in the sprout's `permissions.network`, or the user said no.
    #[error("the request was not allowed: {0}")]
    Denied(String),
    #[error("the request was cancelled")]
    Cancelled,
}

pub trait HttpClient: Send + Sync {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, HttpError>> + Send;
}
