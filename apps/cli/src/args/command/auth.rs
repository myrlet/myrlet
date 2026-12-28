//! Administration and credential lifecycle command models.

use protocol::LocalAdminCommand;

/// Administration and credential lifecycle commands.
pub enum AuthCommand {
    Login {
        hub_url: Option<String>,
        credential_id: Option<String>,
    },
    Logout,
    Whoami,
    Enroll {
        ttl_seconds: Option<u64>,
        suggested_worker_id: Option<String>,
        auto_approve: bool,
    },
    ApproveWorker {
        id: String,
    },
    RotateWorker {
        id: String,
    },
    RotateWebToken {
        local: bool,
    },
    /// Replace the shared Web login credential with a chosen passphrase; always local.
    RotateWebPassword,
    RevokeWorker {
        id: String,
    },
    RevokeCredential {
        credential_id: String,
        local: bool,
    },
    /// Revoke every remote Admin credential and clear the Web token; always local.
    RevokeAll,
}

impl AuthCommand {
    pub(crate) fn requires_admin(&self) -> bool {
        match self {
            Self::Login { .. }
            | Self::Logout
            | Self::Whoami
            | Self::RotateWebToken { local: true }
            | Self::RotateWebPassword
            | Self::RevokeCredential { local: true, .. }
            | Self::RevokeAll => false,
            Self::Enroll { .. }
            | Self::ApproveWorker { .. }
            | Self::RotateWorker { .. }
            | Self::RotateWebToken { local: false }
            | Self::RevokeWorker { .. }
            | Self::RevokeCredential { local: false, .. } => true,
        }
    }

    pub(crate) fn local_admin(&self) -> Option<LocalAdminCommand> {
        match self {
            Self::RotateWebToken { local: true } => Some(LocalAdminCommand::WebTokenRotate),
            Self::RevokeCredential {
                credential_id,
                local: true,
            } => Some(LocalAdminCommand::CredentialRevoke {
                credential_id: credential_id.clone(),
            }),
            Self::RevokeAll => Some(LocalAdminCommand::RevokeAll),
            _ => None,
        }
    }
}
