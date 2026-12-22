// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! A fake [`HttpClient`](crate::http::HttpClient) for tests: answers from a script, in order, and keeps what it
//! was asked. It never touches the network.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::http::{HttpClient, HttpError, HttpRequest, HttpResponse};

#[derive(Default)]
pub struct RecordedHttp {
    answers: Mutex<VecDeque<Result<HttpResponse, HttpError>>>,
    seen: Mutex<Vec<HttpRequest>>,
}

impl RecordedHttp {
    pub fn new() -> Self {
        Self::default()
    }

    /// The next answer: a status and a JSON body.
    pub fn respond_json(self, status: u16, body: &serde_json::Value) -> Self {
        self.respond(Ok(HttpResponse {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: body.to_string().into_bytes(),
        }))
    }

    pub fn respond(self, answer: Result<HttpResponse, HttpError>) -> Self {
        self.answers.lock().unwrap().push_back(answer);
        self
    }

    /// Every request sent so far, in order.
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.seen.lock().unwrap().clone()
    }
}

impl HttpClient for RecordedHttp {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        self.seen.lock().unwrap().push(request);
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(HttpError::Network("no recorded answer left".to_owned())))
    }
}
