// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The `graft.ssh.*` methods (SSH). They belong to the machine, not to a repository, so they take no queue.
//! Their params can hold a passphrase: they are never logged and derive no `Debug`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use graft_core::ssh::{Ssh, SshError, Tested};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::server::Server;
use crate::wire::*;

impl From<SshError> for RpcError {
    fn from(failure: SshError) -> Self {
        let text = failure.to_string();
        let code = match failure {
            SshError::Invalid(_) => return RpcError::params(text),
            SshError::Missing(_) => "GIT-R-SSH-MISSING",
            SshError::Slow(_) => "GIT-R-SSH-TIMEOUT",
            SshError::Failed(_) => "GIT-R-SSH-FAILED",
            SshError::Io(_) => "GIT-R-SSH-WRITEFAIL",
        };
        RpcError::new(error::CONFLICT, code, text)
    }
}

/// OpenSSH in the user's home, asking Graft's own binary for passphrases.
pub(crate) fn at_home(home: PathBuf) -> Option<Ssh> {
    Some(Ssh::new(home, std::env::current_exe().ok()?))
}

fn keys(ssh: &Ssh) -> Result<Value, SshError> {
    let keys: Vec<Value> = ssh
        .keys()?
        .iter()
        .map(|k| {
            json!({
                "path": k.path.to_string_lossy(),
                "public": k.public,
                "kind": k.kind,
                "fingerprint": k.fingerprint,
                "comment": k.comment,
                "inAgent": k.in_agent,
            })
        })
        .collect();
    Ok(json!({ "keys": keys }))
}

impl Server {
    async fn with_ssh(
        self: &Arc<Self>,
        job: impl FnOnce(&Ssh) -> Result<Value, SshError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        let ssh = self.ssh.get().cloned().ok_or_else(|| {
            RpcError::new(
                error::CONFLICT,
                "GIT-R-SSH-NOHOME",
                "Graft cannot find your home folder".to_owned(),
            )
        })?;
        tokio::task::spawn_blocking(move || job(&ssh))
            .await
            .map_err(|_| RpcError::internal("a blocking task failed"))?
            .map_err(RpcError::from)
    }

    pub(crate) async fn ssh_keys(self: &Arc<Self>) -> Result<Value, RpcError> {
        self.with_ssh(keys).await
    }

    pub(crate) async fn ssh_generate(
        self: &Arc<Self>,
        p: SshGenerateParams,
    ) -> Result<Value, RpcError> {
        self.with_ssh(move |ssh| {
            ssh.generate(&p.name, &p.comment, &p.passphrase)?;
            keys(ssh)
        })
        .await
    }

    pub(crate) async fn ssh_add(self: &Arc<Self>, p: SshAddParams) -> Result<Value, RpcError> {
        self.with_ssh(move |ssh| {
            ssh.add_to_agent(Path::new(&p.path), &p.passphrase)?;
            keys(ssh)
        })
        .await
    }

    pub(crate) async fn ssh_test(self: &Arc<Self>, p: SshTestParams) -> Result<Value, RpcError> {
        self.with_ssh(move |ssh| {
            let tested = ssh.test(&p.host, p.key.as_deref().map(Path::new))?;
            let (result, login, detail) = match tested {
                Tested::Authenticated(login) => ("authenticated", login, None),
                Tested::UnknownHost => ("unknownHost", None, None),
                Tested::Denied => ("denied", None, None),
                Tested::Failed(said) => ("failed", None, Some(said)),
            };
            Ok(json!({ "result": result, "login": login, "detail": detail }))
        })
        .await
    }

    pub(crate) async fn ssh_scan(self: &Arc<Self>, p: SshHostParams) -> Result<Value, RpcError> {
        self.with_ssh(move |ssh| {
            let key = ssh.scan(&p.host)?;
            Ok(json!({ "line": key.line, "fingerprint": key.fingerprint, "verified": key.verified }))
        })
        .await
    }

    pub(crate) async fn ssh_trust(self: &Arc<Self>, p: SshTrustParams) -> Result<Value, RpcError> {
        self.with_ssh(move |ssh| {
            ssh.trust(&p.host, &p.line)?;
            Ok(json!({}))
        })
        .await
    }
}
